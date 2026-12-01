"""Package a staged arm64 plugin host, then verify its signed components from the mounted image."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import runpy
import subprocess
import tempfile


STAGER = runpy.run_path(str(Path(__file__).with_name("stage-macos-plugin-renderer.py")))
BUNDLE_ID = "com.uipilot.launcher"


def run(*args, **kwargs):
    return subprocess.run(args, capture_output=True, check=True, **kwargs).stdout


def check(app, identity):
    contents = app / "Contents"
    exe = contents / "MacOS/UiPilot_tools"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != BUNDLE_ID or info.get("CFBundleExecutable") != exe.name:
        raise ValueError("Expected the product host bundle")
    if not STAGER["build_marker"](exe, b"__uiprdoc", b"UIPILOT-DOC-0001"):
        raise ValueError("Expected an installed-document host")
    renderer = contents / "Helpers/UiPilot Plugin Renderer.app/Contents/Info.plist"
    protocol = plistlib.loads(renderer.read_bytes()).get("UiPilotInstalledDocumentProtocol")
    if type(protocol) is not int or protocol != 1:
        raise ValueError("Installed-document renderer missing")
    if not (contents / "XPCServices/PluginRuntime.xpc/Contents/MacOS/PluginRuntime").is_file():
        raise ValueError("PluginRuntime is missing")
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
    signing = subprocess.run(["/usr/bin/codesign", "-dvvv", app], capture_output=True, check=True, text=True).stderr.splitlines()
    if identity:
        if not any(line.startswith("Authority=Developer ID Application:") for line in signing):
            raise ValueError("Expected a Developer ID Application signature")
        run("/usr/bin/codesign", "--verify", "--strict", "-R=anchor apple generic", app)
        with tempfile.TemporaryDirectory() as temp:
            prefix = Path(temp) / "cert"
            run("/usr/bin/codesign", "-d", f"--extract-certificates={prefix}", app)
            if hashlib.sha1((Path(temp) / "cert0").read_bytes()).hexdigest().upper() != identity:
                raise ValueError("App and disk image signing identities differ")
    elif "Signature=adhoc" not in signing:
        raise ValueError("Expected an ad-hoc control signature")

    for flag, field, passed in [("--plugin-runtime-preflight", "connectionsCreated", "eligibleNotConnected"),
                                ("--plugin-renderer-preflight", "rendererStarts", "eligibleNotStarted")]:
        result = subprocess.run([exe, flag], capture_output=True, text=True, timeout=120)
        expected = {"status": passed if identity else "blockedSigningIdentity", field: 0}
        if result.returncode != (0 if identity else 3) or json.loads(result.stdout) != expected:
            raise ValueError(f"{flag} rejected the expected package profile")
    return next(line for line in signing if line.startswith("CDHash="))


def package(app, destination, identity):
    destination = destination.parent.resolve(strict=True) / destination.name
    if destination.suffix.lower() != ".dmg" or os.path.lexists(destination) or app in destination.parents:
        raise ValueError("Choose a new .dmg output file")
    with tempfile.TemporaryDirectory(dir=destination.parent) as scratch:
        work = Path(scratch)
        files = work / "files"
        files.mkdir()
        staged = files / "UiPilot.app"
        run("/usr/bin/ditto", app, staged)
        signature = check(staged, identity)
        (files / "Applications").symlink_to("/Applications")
        image = work / "UiPilot.dmg"
        run("/usr/bin/hdiutil", "create", "-quiet", "-volname", "UiPilot", "-fs", "HFS+", "-format", "UDZO",
            "-srcfolder", files, image)
        if identity:
            run("/usr/bin/codesign", "--sign", identity, "--timestamp", image)
            run("/usr/bin/codesign", "--verify", "--strict", image)
        run("/usr/bin/hdiutil", "verify", image)
        mount = work / "mounted"
        mount.mkdir()
        run("/usr/bin/hdiutil", "attach", image, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount)
        try:
            if check(mount / "UiPilot.app", identity) != signature:
                raise ValueError("Mounted app signature differs from staged app")
        finally:
            run("/usr/bin/hdiutil", "detach", mount)
        os.link(image, destination)
    with destination.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    print(json.dumps({"file": destination.name, "sha256": digest, "hostCdHash": signature.split("=", 1)[1],
                      "signature": "developer-id" if identity else "adhoc-control", "notarized": False}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("staged_app", type=Path)
    parser.add_argument("new_dmg", type=Path)
    profiles = parser.add_mutually_exclusive_group(required=True)
    profiles.add_argument("--identity", help="Developer ID Application certificate SHA-1 used for the input app")
    profiles.add_argument("--adhoc-control", action="store_true", help="build the local zero-start rejection control")
    args = parser.parse_args()
    identity = args.identity.upper() if args.identity else None
    if args.identity is not None and (not identity or not re.fullmatch("[0-9A-F]{40}", identity)):
        parser.error("Expected a certificate SHA-1")
    try:
        package(args.staged_app.resolve(strict=True), args.new_dmg.absolute(), identity)
    except subprocess.CalledProcessError as error:
        parser.exit(1, (error.stderr or b"").decode(errors="replace") + f"\n{error}\n")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")
