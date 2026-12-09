from contextlib import nullcontext
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parent
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    build = runpy.run_path(str(SCRIPTS / "build-desktop.py"))


class DesktopBuildTests(unittest.TestCase):
    def test_menu_maps_the_first_choice_to_the_local_host(self):
        for host, expected in (("win32", ["windows", "plugins"]),
                               ("darwin", ["macos", "plugins"]), ("linux", ["plugins"])):
            with self.subTest(host=host):
                self.assertEqual([key for key, _ in build["menu_targets"](host)], expected)

    def test_rebuild_choice_requires_the_current_platform_source(self):
        choices = build["screenshot_choices"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "tools"
            root.mkdir()
            mac = root.parent / "mac_acc"
            win = root.parent / "rust_uia"
            with patch.dict(os.environ, {"UIPILOT_MAC_ACC_ROOT": str(mac),
                                         "UIPILOT_RUST_UIA_ROOT": str(win)}):
                def modes(platform):
                    return [mode for mode, _ in choices(root, platform, "0.22.1-dev")]
                self.assertEqual(modes("windows"), ["reuse"])
                self.assertEqual(modes("macos"), ["reuse"])
                (mac / "scripts").mkdir(parents=True)
                (mac / "scripts/build-package.py").touch()
                self.assertEqual(modes("macos"), ["reuse", "rebuild"])
                self.assertEqual(modes("windows"), ["reuse"])
                (win / "src").mkdir(parents=True)
                (win / "Cargo.toml").touch()
                (win / "src/main.rs").touch()
                self.assertEqual(modes("windows"), ["reuse", "rebuild"])
                (mac / "scripts/build-package.py").unlink()
                self.assertEqual(modes("macos"), ["reuse"])
                self.assertEqual([mode for mode, _ in choices(root, "macos", "0.22.1")],
                                 [None, "reuse"])

    def test_interactive_host_versions(self):
        choose = build["select_host_version"]
        cases = [
            ([0], [], "0.22.1-dev"),
            (None, [], None),
            ([1], [""], "0.22.1"),
            ([1], ["0.22.x", "0.22.2-dev", "65536.0.0", "00.22.2", "0.22.2"], "0.22.2"),
            ([1], ["q"], None),
        ]
        for selection, responses, version in cases:
            with self.subTest(selection=selection, responses=responses):
                with patch.dict(choose.__globals__, {"menu": lambda *_: selection}), \
                     patch("builtins.input", side_effect=responses), patch("builtins.print"):
                    self.assertEqual(choose("0.22.1"), version)

    def test_dev_build_requires_reviewed_helpers_and_uses_elements_builder(self):
        build_mac = build["build_mac"]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {}, clear=True):
            root = Path(temp).resolve()
            with patch.dict(build_mac.__globals__, ROOT=root, OUTPUT=root / "out"), \
                 patch.dict(build_mac.__globals__, mac_build_environment=lambda: {}), \
                 patch("subprocess.run") as run:
                with self.assertRaisesRegex(ValueError, "macos_reviewed_g0_app"):
                    build_mac(None, "0.22.1-dev")
                run.assert_not_called()
                reviewed = root / "Reviewed.app"
                reviewed.mkdir()
                (root / ".uipilot-local.json").write_text('{"macos_reviewed_g0_app":"Reviewed.app"}')
                with patch("shutil.which", return_value=None), self.assertRaisesRegex(ValueError, "CEF"):
                    build_mac(None, "0.22.1-dev")
                run.assert_not_called()
                (root / "cef.tar.bz2").touch()
                (root / "cmake").touch()
                (root / ".uipilot-local.json").write_text(
                    '{"macos_reviewed_g0_app":"Reviewed.app","macos_cef_archive":"cef.tar.bz2","macos_cmake":"cmake"}')
                app = build_mac(None, "0.22.1-dev")
                command = run.call_args.args[0]
                self.assertIn("scripts/build-macos-screenshot-elements.py", command)
                self.assertEqual(command[command.index("--reviewed-g0-app") + 1], reviewed.resolve())
                self.assertEqual(command[command.index("--app-version") + 1], "0.22.1-dev")
                self.assertEqual(command[command.index("--cef-archive") + 1], root / "cef.tar.bz2")
                self.assertEqual(command[command.index("--cmake") + 1], root / "cmake")
                self.assertEqual(app.parent, command[command.index("--output") + 1])

                with patch("package.read_json", return_value={"macos_screenshot_packages": "inputs",
                          "macos_cef_archive": "cef.tar.bz2", "macos_cmake": "cmake"}):
                    build_mac(None, "0.22.1-dev")
                command = run.call_args.args[0]
                self.assertEqual(command[command.index("--provider") + 1], root / "inputs/provider")
                self.assertEqual(command[command.index("--hover-preview") + 1], root / "inputs/hover-preview")

    def test_reuse_build_passes_locked_components_without_local_sources(self):
        build_mac = build["build_mac"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory = root / "downloaded"
            spec = {"files": {"manifest.json": "1" * 64}}
            with patch.dict(build_mac.__globals__, ROOT=root, OUTPUT=root / "out",
                            mac_build_environment=lambda: {},
                            unpack_component=lambda *_: nullcontext((directory, spec))), \
                 patch("subprocess.run") as run:
                build_mac(None, "0.22.1", "reuse")
            args = run.call_args.args[0]
            self.assertEqual(args[args.index("--provider") + 1], directory / "screenshot/provider")
            self.assertEqual(args[args.index("--hover-preview") + 1], directory / "screenshot/hover-preview")
            self.assertEqual(args[args.index("--source-receipt") + 1], spec["files"]["manifest.json"])

    @unittest.skipIf(os.name == "nt", "uses POSIX executable fixtures for the Mac build")
    def test_cached_arm_compiler_after_incompatible_path_compiler(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            cache = home / "Library/Caches/UiPilotBuild"
            (cache / "cargo").mkdir(parents=True)
            native = cache / "toolchain/bin"
            first = home / "bin"
            for directory, host in [(first, "x86_64-apple-darwin"), (native, "aarch64-apple-darwin")]:
                directory.mkdir(parents=True)
                for name, output in [("rustc", f"host: {host}"), ("cargo", "cargo 1.96.1")]:
                    tool = directory / name
                    tool.write_text(f"#!/bin/sh\necho '{output}'\n")
                    tool.chmod(0o755)
            with patch.dict(os.environ, {"HOME": temp, "PATH": str(first),
                                         "CARGO_TARGET_DIR": str(home / "custom-target")}, clear=True):
                env = build["mac_build_environment"]()
                self.assertEqual(env["PATH"].split(os.pathsep)[0], str(native))
                self.assertEqual(env["CARGO_HOME"], str(cache / "cargo"))
                self.assertEqual(env["CARGO_TARGET_DIR"], os.environ["CARGO_TARGET_DIR"])
                self.assertEqual(os.environ["PATH"], str(first))
