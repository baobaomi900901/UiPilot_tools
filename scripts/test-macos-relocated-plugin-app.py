"""Verify a local dev App's real plugin services after installing a copy in Applications."""
import argparse
from pathlib import Path
import plistlib
import subprocess
import tempfile


def check_installed(app, archives):
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    service = app / "Contents/XPCServices/PluginRuntime.xpc"
    entitlements = subprocess.check_output(["codesign", "-d", "--entitlements", "-", "--xml", service])
    if plistlib.loads(entitlements) != {"com.apple.security.app-sandbox": True}:
        raise ValueError("Expected sandboxed plugin service without file access exceptions")
    executable = app / "Contents/MacOS/UiPilot_tools"
    subprocess.run([executable, "--plugin-runtime-local-qa-preflight"], check=True, timeout=60)
    for archive in archives:
        subprocess.run([executable, "--plugin-local-qa-validate", archive], check=True, timeout=60)
    for mode in ("--plugin-runtime-local-qa-smoke", "--plugin-runtime-local-qa-renderer-smoke"):
        subprocess.run([executable, mode], check=True, timeout=120)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("archives", nargs="*", type=Path, help="compatible plugin archives")
    args = parser.parse_args()
    source = args.app.resolve(strict=True)
    info = plistlib.loads((source / "Contents/Info.plist").read_bytes())
    if info.get("UiPilotLocalPluginQA") is not True or info.get("CFBundleIdentifier") != "com.uipilot.launcher.local-qa":
        parser.error("Expected the internal local plugin development App")
    with tempfile.TemporaryDirectory(prefix=".UiPilot-plugin-check-", dir="/Applications") as temporary:
        installed = Path(temporary) / source.name
        subprocess.run(["ditto", source, installed], check=True)
        check_installed(installed, [path.resolve(strict=True) for path in args.archives])
