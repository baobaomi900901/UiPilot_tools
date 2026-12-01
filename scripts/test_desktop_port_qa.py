"""Exercise the focused launcher verifier without starting a desktop application."""

import importlib.util
import json
import os
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("launcher_qa", Path(__file__).with_name("verify-macos-launcher-qa.py"))
qa = importlib.util.module_from_spec(spec)
spec.loader.exec_module(qa)


class FocusedReceipts(unittest.TestCase):
    def test_runner_requires_its_own_unlocked_console_session(self):
        console_user = {"kCGSSessionUserIDKey": os.getuid(), "kCGSSessionOnConsoleKey": True, "kCGSessionLoginDoneKey": True}
        unlocked = {"IOConsoleLocked": False, "IOConsoleUsers": [console_user]}
        with patch.object(qa.subprocess, "check_output", return_value=plistlib.dumps(unlocked)):
            qa.check_console()
        for other in (dict(unlocked, IOConsoleLocked=True), dict(unlocked, IOConsoleUsers=[]),
                      dict(unlocked, IOConsoleUsers=[dict(console_user, kCGSSessionUserIDKey=os.getuid() + 1)])):
            with self.subTest(other=other), patch.object(qa.subprocess, "check_output", return_value=plistlib.dumps(other)):
                with self.assertRaisesRegex(SystemExit, "unlocked desktop"):
                    qa.check_console()

    def test_locked_reset_cannot_certify_focused_pomodoro_stop(self):
        receipt = {"status": "launcherSmokePassed", "scope": "focusedLauncher", "focusTested": True}
        focused = {"trigger": "focus", "locked": False, "focused": True, "shown": True, "nativeStopped": True}
        reset = {"trigger": "reset", "locked": True, "focusTested": False, "nativeStopped": True}
        for stop in (focused, reset):
            with self.subTest(stop=stop), tempfile.TemporaryDirectory() as scratch:
                records = [{"pomodoroStop": stop}, {"launcherSmokeStage": "pomodoroNativePlaybackStopped"}, receipt]
                command = "print(" + repr("\n".join(map(json.dumps, records))) + ")"
                args = (sys.executable, Path(scratch), "pomodoro", ["-c", command], os.environ,
                        receipt, ["pomodoroNativePlaybackStopped"])
                if stop == focused:
                    qa.verify(*args)
                else:
                    with self.assertRaisesRegex(SystemExit, "focused Pomodoro stop receipt"):
                        qa.verify(*args)


if __name__ == "__main__":
    unittest.main()
