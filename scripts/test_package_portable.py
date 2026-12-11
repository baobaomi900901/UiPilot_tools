import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import package


class PortableTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="便携 打包 ")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.tauri = self.root / "src-tauri"
        self.candidate = self.tauri / "target/release/UiPilot_tools.exe"
        self.candidate.parent.mkdir(parents=True)
        self.resource = self.tauri / "resources/sounds/notify.wav"
        self.resource.parent.mkdir(parents=True)
        self.resource.write_bytes(b"notification")
        package.write_json(self.tauri / "tauri.conf.json", {
            "productName": "UiPilot_tools", "mainBinaryName": "UiPilot_tools",
            "version": "0.22.1", "bundle": {"resources": ["resources/obsolete.bin"]},
        })
        package.write_json(self.tauri / "tauri.windows.conf.json", {
            "bundle": {"resources": ["resources/sounds/notify.wav"]},
        })
        self.calls = []

    def request(self):
        return package.new_run(self.root, "portable", app_version="0.22.1-test.26.1.2",
                               edition="test", display_version="0.22.1_test_26.01.02")

    def command(self, args, req):
        import os
        self.assertIn("UIPILOT_PROVIDER_BUILD_SESSION", os.environ)
        self.calls.append(args)
        if "--no-bundle" in args:
            self.assertNotIn("--bundles", args)
            self.assertFalse(self.candidate.exists(), "old executable must be isolated")
            config = Path(args[args.index("--config") + 1])
            self.assertEqual(package.read_json(config), {"version": req["version"]})
            self.candidate.write_bytes(self.image())
        return 0

    def image(self):
        data = bytearray(90)
        data[:2], data[64:68] = b"MZ", b"PE\0\0"
        struct.pack_into("<I", data, 60, 64)
        struct.pack_into("<H", data, 68, 0x8664)
        struct.pack_into("<H", data, 88, 0x20b)
        return data

    def build(self, req, command=None):
        with patch("provider_build.shutil.which", return_value="node.exe"):
            return package.build(req, ("node.exe", "npm-cli.js"), command or self.command)

    def test_builds_validated_windows_zip_without_nsis(self):
        req = self.request()
        result = self.build(req)
        self.assertEqual(len(self.calls), 3)
        self.assertEqual(self.calls[1][-2:], ["scripts/provider_build.py", "validate"])
        self.assertEqual(self.calls[2][-2:], ["run", "stage:managed-everything:production"])
        destination = package.publish(req, result)
        self.assertEqual(destination.parent, self.root / "artifacts/packages/windows")
        self.assertEqual(destination.name, "UiPilot_tools_0.22.1_test_26.01.02_x64.zip")
        prefix = destination.stem + "/"
        with zipfile.ZipFile(destination) as archive:
            self.assertEqual(set(archive.namelist()), {prefix + name for name in (
                "UiPilot_tools.exe", "resources/sounds/notify.wav", "manifest.json")})
            manifest = json.loads(archive.read(prefix + "manifest.json"))
            self.assertEqual(manifest["edition"], "test")
            self.assertEqual(manifest["version"], req["version"])
            self.assertEqual(manifest["displayVersion"], req["displayVersion"])
            self.assertEqual(manifest["files"]["resources/sounds/notify.wav"],
                             {"size": 12, "sha256": package.hash_file(self.resource)})

    def test_failed_native_build_preserves_existing_archive_and_executable(self):
        req = self.request()
        self.candidate.write_bytes(b"old executable")
        published = self.root / "artifacts/packages/windows/UiPilot_tools_0.22.1_test_26.01.02_x64.zip"
        published.parent.mkdir(parents=True)
        published.write_bytes(b"old archive")
        with self.assertRaisesRegex(RuntimeError, "exit 7"):
            self.build(req, lambda *_: 7)
        self.assertEqual(self.candidate.read_bytes(), b"old executable")
        self.assertEqual(published.read_bytes(), b"old archive")

    def test_rejects_old_host_when_successful_command_produces_no_output(self):
        self.candidate.write_bytes(self.image())
        with self.assertRaisesRegex(ValueError, "fresh"):
            self.build(self.request(), lambda *_: 0)

    def test_rejects_wrong_architecture(self):
        image = self.image()
        struct.pack_into("<H", image, 68, 0x14c)
        self.image = lambda: image
        with self.assertRaisesRegex(ValueError, "x64"):
            self.build(self.request())

    def test_rejects_missing_declared_resource(self):
        self.resource.unlink()
        with self.assertRaisesRegex(ValueError, "notify.wav"):
            self.build(self.request())

    def test_rejects_reparse_resource(self):
        ordinary = package.is_reparse
        with patch("package.is_reparse", side_effect=lambda path: path == self.resource or ordinary(path)):
            with self.assertRaisesRegex(ValueError, "notify.wav"):
                self.build(self.request())

    def test_failed_production_validation_does_not_stage_archive(self):
        req = self.request()

        def command(args, request):
            result = self.command(args, request)
            return 9 if args[-1] == "stage:managed-everything:production" else result

        with self.assertRaisesRegex(RuntimeError, "exit 9"):
            self.build(req, command)
        self.assertEqual(list(Path(req["runDirectory"]).glob("*.zip")), [])


    def test_rejects_staged_zip_with_wrong_display_version(self):
        req = self.request()
        result = self.build(req)
        wrong = Path(result["artifact"]).with_name("old-version.zip")
        Path(result["artifact"]).rename(wrong)
        result["artifact"] = str(wrong)
        with self.assertRaisesRegex(ValueError, "Unexpected artifact path"):
            package.publish(req, result)
        self.assertFalse((self.root / "artifacts/packages/windows").exists())
