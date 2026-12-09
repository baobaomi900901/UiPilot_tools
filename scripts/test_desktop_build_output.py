import io
import os
from unittest.mock import MagicMock, patch
from pathlib import Path
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

from desktop_build_output import BuildOutput, owned_command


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

                def start(args, cwd, env, log, stdout):
                    stdout.write(b"partial report\n")
                    stdout.flush()
                    return launch.return_value

                with patch("desktop_build_output.owned_command", side_effect=start), \
                     patch.object(runner.progress, "tick") as tick, \
                     patch("desktop_build_output.sleep", side_effect=[None, KeyboardInterrupt]), \
                     self.assertRaises(KeyboardInterrupt):
                    runner.capture((sys.executable, "-c", "pass"), cwd=directory, stage="Build")
                self.assertEqual(tick.call_count, 2)
                self.assertIs(launch.return_value.__exit__.call_args.args[0], KeyboardInterrupt)
                self.assertIn("partial report", doc.read_text(encoding="utf-8"))

    @unittest.skipUnless(os.name == "nt", "Windows Job Object behavior")
    def test_windows_runner_rejects_custom_environment(self):
        with self.assertRaisesRegex(ValueError, "environment"), \
             owned_command((sys.executable, "-c", "pass"), Path.cwd(), {}, None):
            self.fail("must reject custom environment before launching a command")

    @unittest.skipUnless(os.name == "nt", "Windows Job Object behavior")
    def test_windows_runner_preserves_caller_handle_inheritance(self):
        import msvcrt

        with tempfile.TemporaryDirectory() as directory:
            doc = Path(directory) / "run.log"
            with doc.open("w", encoding="utf-8") as stream, redirect_stdout(io.StringIO()):
                handle = msvcrt.get_osfhandle(stream.fileno())
                was_inheritable = os.get_handle_inheritable(handle)
                runner = BuildOutput(stream, False)
                runner.run((sys.executable, "-c", "pass"), cwd=directory, stage="Build")
                self.assertEqual(os.get_handle_inheritable(handle), was_inheritable)

    def test_capture_returns_only_stdout_and_logs_both_streams(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "run.log"
            with path.open("w", encoding="utf-8") as stream, redirect_stdout(io.StringIO()):
                runner = BuildOutput(stream, False)
                result = runner.capture((sys.executable, "-c",
                                         "import sys; print('json report'); print('build trace', file=sys.stderr)"),
                                        cwd=directory, stage="Capture")
            self.assertEqual(result.strip(), "json report")
            log = path.read_text(encoding="utf-8").splitlines()
            self.assertIn("build trace", log)
            self.assertIn("json report", log)
