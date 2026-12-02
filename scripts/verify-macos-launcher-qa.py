"""Run isolated plugin scenarios from a staged local-QA bundle on an unlocked desktop."""

import argparse
import hashlib
import json
import os
import plistlib
import signal
from pathlib import Path
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BUSINESS = ("clipboard-history", "notes", "ocr", "pomodoro", "translate")


LAUNCHER = "--plugin-local-qa-launcher-smoke"
SCENARIOS = [
    ("launcher", {}, ["return", "panelMenuSubmit", "panelEscapeHideAndReopen", "windowReuseAndReopen"]),
    ("history", {"UIPILOT_CLIPBOARD_HISTORY_SMOKE": "1"}, ["historyFocusedEnterCopiedOnPrivateBoard"]),
    ("share", {"UIPILOT_SHARE_SMOKE": "1"}, ["shareCancelAndRetry", "shareExactTextReceived"]),
    ("providers", {"UIPILOT_PROVIDER_SMOKE": "1"}, ["ocrOriginalImageDeniedReadonly", "translateOriginalSharePrefillAndDenial"]),
    ("storage", {"UIPILOT_STORAGE_SMOKE": "1"}, ["QaNotesReopened", "QaStoreQuotaRecovery", "QaWindowStorageRequestBound"]),
    ("custom-entry", {"UIPILOT_STORAGE_SMOKE": "1", "UIPILOT_CUSTOM_ENTRY_SMOKE": "1"},
     ["customPanelEntryArchive", "customWindowEntryArchive", "QaNotesReopened", "QaWindowStorageRequestBound"]),
    ("workbench", {"UIPILOT_WORKBENCH_SMOKE": "1"}, ["workbenchSystemOpenPanelCancelled", "workbenchReopenedDraftAndCancelledSystemSheet"]),
    ("pomodoro", {"UIPILOT_POMODORO_SMOKE": "quick"}, ["pomodoroWaitingThreeSeconds", "pomodoroMessageAndNativePlayback", "pomodoroNativePlaybackStopped"]),
]


def check_console():
    # IOConsoleLocked also detects a transition to the login screen during a scenario.
    raw = subprocess.check_output(["/usr/sbin/ioreg", "-a", "-n", "Root", "-d1"], timeout=10)
    console = plistlib.loads(raw)
    active = any(user.get("kCGSSessionOnConsoleKey") is True and
                 user.get("kCGSSessionUserIDKey") == os.getuid() and
                 user.get("kCGSessionLoginDoneKey") is True for user in console.get("IOConsoleUsers", []))
    if console.get("IOConsoleLocked") is not False or not active:
        raise SystemExit("Focused launcher QA requires this runner's logged-in, unlocked desktop")


def verify(executable, output, name, flags, env, expected, checkpoints, installed=None):
    if flags == [LAUNCHER]:
        check_console()
    log = output / f"{name}.log"
    with log.open("x") as stream, (output / f"{name}.stderr.log").open("x") as diagnostics:
        with subprocess.Popen([executable, *flags], env=env, stdout=stream, stderr=diagnostics,
                              start_new_session=True) as run:
            try:
                run.wait(timeout=180)
            except BaseException:
                # CEF child processes in this smoke's process group can survive a parent-only kill.
                try:
                    os.killpg(run.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                raise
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
    if installed:
        for plugin, digest in installed.items():
            actual = [r.get("sha256") for r in records if r.get("installedArchive") == plugin]
            if actual != [digest]:
                missing.append(f"installation receipt for {plugin} ({digest})")
    if name == "pomodoro":
        # The host can start unlocked, then take its locked-session reset path at expiry.
        # Both paths emit the 'stopped' stage; only the focus receipt covers the UI action.
        stops = [item["pomodoroStop"] for item in records if "pomodoroStop" in item]
        focus_stop = {"trigger": "focus", "locked": False, "shown": True, "focused": True, "nativeStopped": True}
        if len(stops) != 1 or not isinstance(stops[0], dict) or any(stops[0].get(k) != v for k, v in focus_stop.items()):
            missing.append("focused Pomodoro stop receipt")
    if run.returncode or any(receipt.get(key) != val for key, val in expected.items()) or missing:
        raise SystemExit(f"{name} failed (exit {run.returncode}, receipt {receipt}, missing {missing}). See {log}")
    if flags == [LAUNCHER]:
        check_console()
    print(f"{name} passed  {receipt}", flush=True)


def verify_archives(executable, output, directory, env, desktop_candidates=False):
    packages = sorted(directory.glob("*.uipilot-plugin"))
    sources = {}
    for name in BUSINESS:
        plugin_id = "com.uipilot." + name
        source = ROOT / "examples/public-plugins" / plugin_id / "package/plugin.json"
        manifest = json.loads(source.read_text(encoding="utf-8"))
        if manifest["pluginId"] != plugin_id:
            raise SystemExit(f"Unexpected source plugin ID in {source}")
        suffix = "" if "macos" in manifest["supportedPlatforms"] else "-mac-qa"
        if desktop_candidates:
            suffix = "-desktop-candidate"
        filename = f"{plugin_id}-{manifest['version']}{suffix}.uipilot-plugin"
        sources[filename] = (plugin_id, manifest["version"])
    if {p.name for p in packages} != sources.keys():
        raise SystemExit("Expected all five current Mac business archives with their published names")
    checksums = [f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}" for p in packages]
    if sorted(checksums) != sorted((directory / "SHA256SUMS").read_text().splitlines()):
        raise SystemExit("Mac QA archive checksums do not match")
    digests = {}
    for package in packages:
        plugin_id, version = sources[package.name]
        with zipfile.ZipFile(package) as archive:
            manifest = json.loads(archive.read("plugin.json"))
        if (manifest["pluginId"], manifest["version"]) != (plugin_id, version):
            raise SystemExit(f"Unexpected plugin identity in {package.name}")
        expected = {"status": "localQaPackageValid", "pluginId": plugin_id, "version": version}
        digests[plugin_id] = hashlib.sha256(package.read_bytes()).hexdigest()
        verify(executable, output, package.stem, ["--plugin-local-qa-validate", package.resolve()], env, expected, [])
    return digests


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("new_log_directory", type=Path)
    parser.add_argument("--business-plugins", type=Path, help="Directory from package-macos-business-qa.py")
    parser.add_argument("--desktop-candidates", action="store_true", help="Expect the common desktop candidate archive names")
    args = parser.parse_args()
    executable = (args.app / "Contents/MacOS/UiPilot_tools").resolve(strict=True)
    output = args.new_log_directory
    output.mkdir()
    env = os.environ.copy()
    for _, overrides, _ in SCENARIOS:
        for name in overrides:
            env.pop(name, None)
    verify(executable, output, "preflight", ["--plugin-runtime-local-qa-preflight"], env,
           {"status": "localQaEligible", "connectionsCreated": 0}, [])
    verify(executable, output, "runtime", ["--plugin-runtime-local-qa-smoke"], env,
           {"status": "localQaSmokePassed", "sandboxDenied": True}, [])
    env.pop("UIPILOT_QA_BUSINESS_ARCHIVES", None)
    digests = {}
    if args.business_plugins:
        digests = verify_archives(executable, output, args.business_plugins, env, args.desktop_candidates)
    for name, overrides, checkpoints in SCENARIOS:
        selected = {"history": ["clipboard-history"], "providers": ["ocr", "translate"],
                    "storage": ["notes"], "pomodoro": ["pomodoro"]}.get(name, [])
        installed = {}
        scenario_env = {**env, **overrides}
        if selected and args.desktop_candidates and args.business_plugins:
            if name == "history":
                checkpoints = ["historyOriginalPanelListAndPaint", "historyListEnterWithoutTargetKeepsPanel"]
            scenario_env["UIPILOT_QA_BUSINESS_ARCHIVES"] = str(args.business_plugins.resolve(strict=True))
            installed = {"com.uipilot." + slug: digests["com.uipilot." + slug] for slug in selected}
        verify(executable, output, name, [LAUNCHER], scenario_env,
               {"status": "launcherSmokePassed", "scope": "focusedLauncher", "focusTested": True}, checkpoints, installed)


if __name__ == "__main__":
    main()
