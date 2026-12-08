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
