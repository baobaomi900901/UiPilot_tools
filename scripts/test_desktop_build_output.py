import io
from unittest.mock import MagicMock, patch
from pathlib import Path
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

from desktop_build_output import BuildOutput


class DesktopBuildOutputTests(unittest.TestCase):
    def test_run_keeps_full_log_and_controls_console_output(self):
        for verbose in (False, True):
            with self.subTest(verbose=verbose), tempfile.TemporaryDirectory() as directory:
                log = Path(directory) / "run.log"
                console = io.StringIO()
                with redirect_stdout(console), log.open("w", encoding="utf-8") as stream:
                    runner = BuildOutput(stream, verbose)
                    runner.run((sys.executable, "-c", "print('raw output'); print('warning: short warning')"),
                               cwd=directory, stage="Build")
                self.assertIn("raw output", log.read_text(encoding="utf-8"))
                self.assertEqual("raw output" in console.getvalue(), verbose)
                self.assertIn("short warning", console.getvalue())
                self.assertIn("Build", console.getvalue())

    def test_cancellation_closes_owned_command_and_silent_commands_tick(self):
        with tempfile.TemporaryDirectory() as directory:
            doc = Path(directory) / "run.log"
            with doc.open("w", encoding="utf-8") as stream, redirect_stdout(io.StringIO()):
                runner = BuildOutput(stream, False)
                launch = MagicMock()
                launch.return_value.__enter__.return_value.poll.return_value = None
                with patch("desktop_build_output.owned_command", launch), \
                     patch.object(runner.progress, "tick") as tick, \
                     patch("desktop_build_output.sleep", side_effect=[None, KeyboardInterrupt]), \
                     self.assertRaises(KeyboardInterrupt):
                    runner.run((sys.executable, "-c", "pass"), cwd=directory, stage="Build")
                self.assertEqual(tick.call_count, 2)
                self.assertIs(launch.return_value.__exit__.call_args.args[0], KeyboardInterrupt)
