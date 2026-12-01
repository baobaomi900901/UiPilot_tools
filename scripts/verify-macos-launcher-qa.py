"""Run isolated plugin scenarios from a staged local-QA bundle on an unlocked desktop."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import zipfile


LAUNCHER = "--plugin-local-qa-launcher-smoke"
SCENARIOS = [
    ("launcher", None, ["return", "panelMenuSubmit", "panelEscapeHideAndReopen", "windowReuseAndReopen"]),
    ("history", "UIPILOT_CLIPBOARD_HISTORY_SMOKE", ["historyFocusedEnterCopiedOnPrivateBoard"]),
    ("share", "UIPILOT_SHARE_SMOKE", ["shareCancelAndRetry", "shareExactTextReceived"]),
    ("providers", "UIPILOT_PROVIDER_SMOKE", ["ocrOriginalImageDeniedReadonly", "translateOriginalSharePrefillAndDenial"]),
    ("storage", "UIPILOT_STORAGE_SMOKE", ["QaNotesReopened", "QaStoreQuotaRecovery", "QaWindowStorageRequestBound"]),
    ("workbench", "UIPILOT_WORKBENCH_SMOKE", ["workbenchSystemOpenPanelCancelled", "workbenchReopenedDraftAndCancelledSystemSheet"]),
    ("pomodoro", "UIPILOT_POMODORO_SMOKE", ["pomodoroWaitingThreeSeconds", "pomodoroMessageAndNativePlayback", "pomodoroNativePlaybackStopped"]),
]


def verify(executable, output, name, flags, env, expected, checkpoints):
    log = output / f"{name}.log"
    with log.open("x") as stream, (output / f"{name}.stderr.log").open("x") as diagnostics:
        run = subprocess.run([executable, *flags], env=env, stdout=stream, stderr=diagnostics, timeout=180)
    records = []
    for line in log.read_text(errors="replace").splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict):
            records.append(record)
    receipt = next((item for item in reversed(records) if "status" in item), {})
    stages = {item.get("launcherSmokeStage") for item in records}
    missing = [stage for stage in checkpoints if stage not in stages]
    if run.returncode or any(receipt.get(key) != val for key, val in expected.items()) or missing:
        raise SystemExit(f"{name} failed (exit {run.returncode}, receipt {receipt}, missing {missing}). See {log}")
    print(f"{name} passed  {receipt}", flush=True)


def verify_archives(executable, output, directory, env):
    packages = sorted(directory.glob("*.uipilot-plugin"))
    ids = set()
    checksums = []
    for package in packages:
        checksums.append(f"{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}")
        with zipfile.ZipFile(package) as archive:
            manifest = json.loads(archive.read("plugin.json"))
        ids.add(manifest["pluginId"])
        expected = {"status": "localQaPackageValid", "pluginId": manifest["pluginId"], "version": manifest["version"]}
        verify(executable, output, package.stem, ["--plugin-local-qa-validate", package.resolve()], env, expected, [])
    expected_ids = {"com.uipilot." + name for name in ("clipboard-history", "notes", "ocr", "pomodoro", "translate")}
    if len(packages) != len(expected_ids) or ids != expected_ids:
        raise SystemExit("Expected all five Mac business archives")
    if sorted(checksums) != sorted((directory / "SHA256SUMS").read_text().splitlines()):
        raise SystemExit("Mac QA archive checksums do not match")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("new_log_directory", type=Path)
    parser.add_argument("--business-plugins", type=Path, help="Directory from package-macos-business-qa.py")
    args = parser.parse_args()
    executable = (args.app / "Contents/MacOS/UiPilot_tools").resolve(strict=True)
    output = args.new_log_directory
    output.mkdir()
    env = os.environ.copy()
    for _, variable, _ in SCENARIOS:
        if variable:
            env.pop(variable, None)
    verify(executable, output, "preflight", ["--plugin-runtime-local-qa-preflight"], env,
           {"status": "localQaEligible", "connectionsCreated": 0}, [])
    verify(executable, output, "runtime", ["--plugin-runtime-local-qa-smoke"], env,
           {"status": "localQaSmokePassed", "sandboxDenied": True}, [])
    if args.business_plugins:
        verify_archives(executable, output, args.business_plugins, env)
    for name, variable, checkpoints in SCENARIOS:
        scenario_env = env.copy()
        if variable:
            scenario_env[variable] = "quick" if name == "pomodoro" else "1"
        verify(executable, output, name, [LAUNCHER], scenario_env,
               {"status": "launcherSmokePassed", "scope": "focusedLauncher", "focusTested": True}, checkpoints)


if __name__ == "__main__":
    main()
