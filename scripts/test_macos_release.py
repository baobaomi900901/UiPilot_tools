"""No private keychain, notarization, credentials or GitHub access in this suite."""
from argparse import Namespace
import os
from pathlib import Path
import plistlib
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import macos_release as mac
import package
import release_batch as release


class MacRelease(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.app = self.root / "UiPilot.app"
        self.contents = self.app / "Contents"
        self.exe = self.contents / "MacOS/UiPilot_tools"
        self.exe.parent.mkdir(parents=True)
        self.exe.write_bytes(b"test-only")
        self.exe.chmod(0o755)
        self.archive = self.root / "sample.app.tar.gz"
        self.identity = "AB" * 20

    @unittest.skipIf(os.name == "nt", "Apple framework links")
    def test_link_layout_and_executable_survive_round_trip(self):
        framework = self.contents / "Helpers/Renderer.app/Contents/Frameworks/Example Framework.framework"
        path = framework / "Versions/A/Resources"
        path.mkdir(parents=True)
        (path / "icon").write_bytes(b"icon")
        (framework / "Versions/Current").symlink_to("A")
        (framework / "Resources").symlink_to("Versions/Current/Resources")
        mac.archive_app(self.app, self.archive)
        check = self.root / "check"
        check.mkdir()
        copied = mac.extract_app(self.archive, check)
        self.assertEqual((copied / framework.relative_to(self.app) / "Resources/icon").read_bytes(), b"icon")
        self.assertTrue(os.access(copied / self.exe.relative_to(self.app), os.X_OK))

    @unittest.skipIf(os.name == "nt", "Apple framework links")
    def test_reject_untrusted_links_devices_and_oversized_archives(self):
        for bad in ("/etc/passwd", "../../peer", "missing"):
            link = self.contents / "link"
            link.symlink_to(bad)
            with self.assertRaises(ValueError):
                mac.archive_app(self.app, self.archive)
            link.unlink()
            self.archive.unlink(missing_ok=True)
        with patch.object(mac, "UNPACKED_LIMIT", 4), self.assertRaises(ValueError):
            mac.archive_app(self.app, self.archive)

    def test_tar_extraction_rejects_special_files_multiple_apps_and_traversal(self):
        for index, (name, kind) in enumerate((("UiPilot.app/socket", tarfile.CHRTYPE),
                ("UiPilot.app/file", tarfile.LNKTYPE), ("Extra.app", tarfile.DIRTYPE),
                ("UiPilot.app/../peer", tarfile.REGTYPE), ("UiPilot.app/escape", tarfile.SYMTYPE))):
            with self.subTest(name=name):
                with tarfile.open(self.archive, "w:gz") as tar:
                    app = tarfile.TarInfo("UiPilot.app")
                    app.type = tarfile.DIRTYPE
                    tar.addfile(app)
                    entry = tarfile.TarInfo(name)
                    entry.type, entry.linkname = kind, "/etc/passwd"
                    tar.addfile(entry)
                scratch = self.root / f"extract-{index}"
                scratch.mkdir()
                with self.assertRaises(ValueError):
                    mac.extract_app(self.archive, scratch)

    def test_preflight_rejects_wrong_version_team_and_app_identity(self):
        (self.root / "src-tauri").mkdir()
        package.write_json(self.root / "src-tauri/tauri.conf.json", {"mainBinaryName":self.exe.name, "identifier":"com.sample"})
        valid = dict(CFBundleShortVersionString="1.2.3", CFBundlePackageType="APPL", CFBundleIdentifier="com.sample", CFBundleExecutable=self.exe.name)
        for change in (dict(CFBundleIdentifier="other"), dict(CFBundleShortVersionString="1.2.2"), {}):
            (self.contents / "Info.plist").write_bytes(plistlib.dumps({**valid, **change}))
            other_team = "TeamIdentifier=OTHER\nAuthority=Developer ID Application: Test\nflags=0x10000(runtime)"
            with patch.object(mac, "external", side_effect=["arm64", "", other_team]), self.assertRaises(ValueError):
                mac.verify_app(self.root, self.app, "1.2.3", "0123456789")

    def test_distribution_build_checks_markers_and_notarization_at_each_stage(self):
        config = {"mainBinaryName": self.exe.name, "identifier": "com.example.product"}
        (self.root / "src-tauri").mkdir()
        package.write_json(self.root / "src-tauri/tauri.conf.json", config)
        attrs = dict(CFBundleExecutable=self.exe.name, CFBundleIdentifier=config["identifier"],
                     CFBundleShortVersionString="1.0.0", CFBundlePackageType="APPL")
        (self.contents / "Info.plist").write_bytes(plistlib.dumps(attrs))
        env = dict(UIPILOT_APP_UPDATE_PUBKEY="public-app", UIPILOT_PLUGIN_UPDATE_PUBKEY="public-plugin",
                   UIPILOT_APP_RELEASE_REPO="example/app", UIPILOT_PLUGIN_RELEASE_REPO="example/plugins")
        self.exe.write_bytes((" host ".join(env.values())).encode())
        flag = "CodeDirectory v=20500 size=123 flags=0x10000(runtime) hashes=1+2"
        def output(*cmd, **kwargs):
            if "-archs" in cmd:
                return "arm64"
            if "-dvvv" in cmd:
                return "TeamIdentifier=TEST\nAuthority=Developer ID Application: Test\n" + flag
            return ""
        with patch.object(mac, "external", side_effect=output) as calls, patch.dict(os.environ, env):
            mac.verify_app(self.root, self.app, "1.0.0", "TEST")
            self.assertIn("stapler", calls.call_args_list[-2].args)
            self.assertIn("--assess", calls.call_args_list[-1].args)
            for flag in ("flags=0x0(none)", "flags=0x10000(runtime)"):
                (self.contents / "Info.plist").write_bytes(plistlib.dumps(
                    {**attrs, "CFBundlePackageType": "APPL" if "none" in flag else "BNDL"}))
                with self.assertRaises(ValueError):
                    mac.verify_app(self.root, self.app, "1.0.0", "TEST")
            (self.contents / "Info.plist").write_bytes(plistlib.dumps(attrs))
            self.exe.write_bytes(b"stale binary")
            with self.assertRaisesRegex(ValueError, "UIPILOT_APP_RELEASE_REPO"):
                mac.verify_app(self.root, self.app, "1.0.0", "TEST")

    @unittest.skipIf(os.name == "nt", "Mac executable permissions")
    def test_adhoc_helpers_must_match_locked_packages_and_compiled_host(self):
        root = Path(__file__).resolve().parents[1]
        with patch.object(mac, "external"):
            staged = mac.stage_adhoc_helpers(root, self.root)
        helpers = self.contents / "Helpers"
        helpers.mkdir()
        pins = []
        for directory, name, resource, manifest in staged:
            shutil.copy2(directory / "bin" / name, helpers / name)
            shutil.copytree(directory, self.contents / "Resources" / resource,
                            ignore=shutil.ignore_patterns("bin"))
            pins.append(manifest["binary"]["sha256"].encode())
        self.assertEqual({p.name for p in helpers.iterdir()}, {"mac-acc-provider", "mac-acc-hover-preview"})
        host = b" ".join(pins)
        mac.verify_adhoc_helpers(root, self.app, host)
        for pin in pins:
            with self.assertRaises(ValueError):
                mac.verify_adhoc_helpers(root, self.app, host.replace(pin, b""))
        for directory, name, resource, manifest in staged:
            helper = helpers / name
            notices = self.contents / "Resources" / resource / "THIRD_PARTY_NOTICES.txt"
            for path in (helper, notices):
                with self.subTest(file=path):
                    original = path.read_bytes()
                    path.write_bytes(b"changed")
                    with self.assertRaises(ValueError):
                        mac.verify_adhoc_helpers(root, self.app, host)
                    path.write_bytes(original)
            helper.chmod(0o644)
            with self.assertRaises(ValueError):
                mac.verify_adhoc_helpers(root, self.app, host)
            helper.chmod(0o755)

    def test_adhoc_host_compiles_with_both_locked_pins_and_no_qa_runtime(self):
        root = Path(__file__).resolve().parents[1]
        build = runpy.run_path(str(root / "scripts/build-desktop.py"))["build_mac_host"]
        with patch.object(mac, "external"):
            helpers = mac.stage_adhoc_helpers(root, self.root)
        provider, preview = helpers
        env = {"UIPILOT_G0_PROVIDER_PACKAGE": "stale", "UIPILOT_LOCAL_SCREENSHOT_PINS": "stale"}
        with patch.dict(build.__globals__, mac_build_environment=lambda: env), \
                patch.object(subprocess, "run", side_effect=RuntimeError("stop before compile")) as run:
            with self.assertRaisesRegex(RuntimeError, "stop before compile"):
                build(None, "1.0.0", None, display_version="1.0.0",
                      distribution_staging=self.root, adhoc_helpers=helpers)
            command = run.call_args.args[0]
            self.assertEqual(set(command[command.index("--features")+1].split(",")),
                             {"macos-screenshot-elements", "macos-find-preview", "macos-update-adhoc"})
            actual = run.call_args.kwargs["env"]
            self.assertEqual(actual["UIPILOT_G0_PROVIDER_PACKAGE"], str(provider.directory))
            self.assertEqual(actual["UIPILOT_LOCAL_SCREENSHOT_PINS"].split(","),
                             [package.hash_file(provider.directory / "manifest.json"),
                              provider.binary_sha, preview.binary_sha])

    @patch.object(mac, "adhoc_marker", return_value=True)
    def test_adhoc_requires_release_marker_hardened_runtime_and_explicit_mode(self, marker):
        (self.root / "src-tauri").mkdir()
        config = {"mainBinaryName": self.exe.name, "identifier": "com.uipilot.launcher"}
        package.write_json(self.root / "src-tauri/tauri.conf.json", config)
        attrs = dict(CFBundleExecutable=self.exe.name, CFBundleIdentifier=config["identifier"],
                     CFBundleShortVersionString="1.0.0", CFBundleVersion="1.0.0", CFBundlePackageType="APPL",
                     UiPilotUpdateProfile="adhoc-v1")
        env = dict(UIPILOT_APP_UPDATE_PUBKEY="public-app", UIPILOT_PLUGIN_UPDATE_PUBKEY="public-plugin",
                   UIPILOT_APP_RELEASE_REPO="example/app", UIPILOT_PLUGIN_RELEASE_REPO="example/plugins")
        self.exe.write_bytes(" ".join(env.values()).encode())
        info = self.contents / "Info.plist"
        signature = "Signature=adhoc\nTeamIdentifier=not set\nflags=0x10002(adhoc,runtime)"
        with patch.dict(os.environ, env):
            info.write_bytes(plistlib.dumps(attrs))
            with patch.object(mac, "external", side_effect=["arm64", "", signature]), \
                    patch.object(mac, "verify_adhoc_helpers") as check:
                mac.verify_app(self.root, self.app, "1.0.0", None, adhoc=True)
                check.assert_called_once()
            marker.return_value = False
            with patch.object(mac, "external", side_effect=["arm64", "", signature]), self.assertRaisesRegex(ValueError, "编译模式"):
                mac.verify_app(self.root, self.app, "1.0.0", None, adhoc=True)
            marker.return_value = True
            for mode, profile, signed in [(False, "adhoc-v1", signature), (True, "test", signature),
                    (True, "adhoc-v1", signature.replace("0x10002", "0x2")),
                    (True, "adhoc-v1", signature.replace("not set", "TEAM"))]:
                info.write_bytes(plistlib.dumps(dict(attrs, UiPilotUpdateProfile=profile)))
                with patch.object(mac, "external", side_effect=["arm64", "", signed]), self.assertRaises(ValueError):
                    mac.verify_app(self.root, self.app, "1.0.0", None, adhoc=mode)

    def test_explicit_adhoc_flag_and_menu(self):
        notes = self.root / "notes.md"
        notes.write_text("test")
        args = ["prepare", "app", "--version", "1.0.0", "--notes-file", str(notes)]
        self.assertFalse(release.arguments(args).adhoc)
        self.assertTrue(release.arguments([*args, "--adhoc"]).adhoc)
        with patch.object(sys, "platform", "darwin"), patch("builtins.input", side_effect=["1.0.0", "test", "n"]):
            request = release.interactive("prepare-adhoc", self.root, self.root, None)
        self.assertEqual(request.channel, "app")
        self.assertTrue(request.adhoc)
        with self.assertRaisesRegex(ValueError, "无法识别"):
            release.adhoc_feed(b'{"macosSigning":"unknown"}')

    def test_wrong_image_signer_is_rejected_before_mounting(self):
        def output(*cmd, **kwargs):
            for arg in cmd:
                if str(arg).startswith("--extract-certificates="):
                    Path(arg.split("=", 1)[1] + "0").write_bytes(b"another signing certificate")
            return ""
        with patch.object(mac, "signing_identity", return_value=(self.identity, "TEST")), \
                patch.object(mac, "external", side_effect=output) as commands, \
                self.assertRaisesRegex(ValueError, "映像签名"):
            mac.verify_distribution(self.root, self.root, "1.0.0")
        self.assertFalse(any("attach" in c.args for c in commands.call_args_list))

    def test_notary_submission_and_stapling_use_different_targets(self):
        payload = self.root / "payload.zip"
        with patch.object(mac, "external", return_value='{"status":"Accepted"}') as external:
            mac.notarize(self.app, payload, "profile")
        first, second = external.call_args_list
        self.assertIn(payload, first.args)
        self.assertIn("--keychain-profile", first.args)
        self.assertEqual(second.args[1:], ("stapler", "staple", self.app))

    def test_submit_rejection_never_staples(self):
        with patch.object(mac, "external", return_value='{"status":"Invalid"}') as external:
            with self.assertRaises(ValueError):
                mac.notarize(self.app, self.root / "payload.zip", "profile")
        self.assertEqual(external.call_count, 1)

    def test_failure_before_upload_when_identity_missing(self):
        with patch.dict(os.environ, {}, clear=True), patch("subprocess.run") as child, self.assertRaises(ValueError):
            mac.build_update(self.root, self.root, "1.0.0")
        child.assert_not_called()

    def test_secrets_not_in_any_build_worker(self):
        secret = dict(APPLE_PASSWORD="password", APPLE_API_KEY_PATH="file", APPLE_CERTIFICATE="cert",
                      TAURI_SIGNING_PRIVATE_KEY="tauri", GH_TOKEN="token", UIPILOT_PLUGIN_SIGNING_KEY_FILE="key")
        with patch.dict(os.environ, secret), release.build_scope():
            self.assertFalse(set(secret) & set(os.environ))
        with patch.dict(os.environ, secret):
            self.assertFalse(set(secret) & set(package.build_environment()))

    def test_inspection_is_offline_and_validates_content_before_display(self):
        name = "app-macos-1.0.0"
        directory = self.root / name
        directory.mkdir()
        package.write_json(directory / "batch.json", {"channel":"app", "repo":"test/mac", "manifest":"latest.json",
            "assets":{"latest.json":{"size":1, "sha256":"b"*64}}})
        args = Namespace(action="inspect", batch=name)
        with patch.object(release.github, "GitHub") as hub, patch.object(release, "getpass") as prompt, \
                patch.object(release, "release_config", return_value={"app":"test/mac"}), \
                self.assertRaises((ValueError, OSError)):
            release.run_release(args, self.root, self.root, None)
        hub.assert_not_called()
        prompt.assert_not_called()

    @patch.object(sys, "platform", "darwin")
    def test_mac_release_config_and_menu(self):
        config = {"app":"test/app", "plugins":"test/plugins","signing_directory":str(self.root),
                  "identity":self.identity, "notary_profile":"profile"}
        package.write_json(self.root / ".uipilot-local.json", {"macos_release":config})
        with patch.dict(os.environ, {"UIPILOT_APP_UPDATE_PUBKEY":"app","UIPILOT_PLUGIN_UPDATE_PUBKEY":"plugin"}, clear=True):
            with release.local_settings(self.root):
                self.assertEqual(os.environ["UIPILOT_MAC_SIGN_IDENTITY"], self.identity)
                self.assertEqual(os.environ["UIPILOT_MAC_NOTARY_PROFILE"], "profile")
            self.assertNotIn("UIPILOT_MAC_NOTARY_PROFILE", os.environ)
        notes = self.root / "notes"
        notes.write_text('{"com.uipilot.notes":"测试"}', encoding="utf-8")
        args = release.arguments(["prepare","plugins","--notes-file",str(notes),"--platform","all",
                                  "--plugin","com.uipilot.notes"])
        self.assertEqual(args.platform, "all")
        self.assertEqual(release.arguments(["inspect","--batch","app-macos-1.0.0"]).action, "inspect")

    @unittest.skipUnless(sys.platform == "darwin", "macOS launcher")
    def test_command_forwards_help_outside_repository(self):
        command = Path(__file__).resolve().parents[1] / "Pack.command"
        result = subprocess.run([command, "--help"], cwd=self.root, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("macos", result.stdout)
