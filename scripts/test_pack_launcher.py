"""Exercise the batch entry with fake launchers; no real build is started."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


@unittest.skipUnless(os.name == "nt", "Windows batch entry")
class PackLauncherTests(unittest.TestCase):
    def test_launcher_priority_arguments_and_exit_code(self):
        entry = Path(__file__).resolve().parents[1] / "Pack.cmd"
        for available, expected, prefix in [
            (["uv", "py", "python"], "uv", "run"),
            (["py", "python"], "py", "-3 -X utf8"),
            (["python"], "python", "-X utf8"),
        ]:
            with self.subTest(expected=expected), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                capture = root / "invocation.txt"
                for launcher in available:
                    (root / f"{launcher}.cmd").write_text(
                        f'@echo off\n> "%PACK_CAPTURE%" echo {launcher} %*\nexit /b 23\n',
                        encoding="ascii")
                env = dict(os.environ, PATH=str(root) + os.pathsep + str(Path(os.environ["SystemRoot"]) / "System32"),
                           PACK_CAPTURE=str(capture), PATHEXT=".COM;.EXE;.BAT;.CMD")
                for args in ("windows --edition release", "resume --batch plugins-20261212-01"):
                    result = subprocess.run(
                        f'"{os.environ.get("COMSPEC", "cmd.exe")}" /d /c call "{entry}" {args} < NUL',
                        cwd=root, env=env, capture_output=True)
                    self.assertEqual(result.returncode, 23, result.stdout + result.stderr)
                    invocation = capture.read_text().strip()
                    self.assertTrue(invocation.startswith(f"{expected} {prefix} "), invocation)
                    self.assertIn("scripts\\build-desktop.py", invocation)
                    self.assertTrue(invocation.endswith(args), invocation)


if __name__ == "__main__":
    unittest.main()
