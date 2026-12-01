"""Stage a separate ordinary UiPilot app for manual Data Protection Keychain QA."""
import argparse
import ctypes
import datetime
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile

BUNDLE = "com.uipilot.launcher"
APP_ID = "com.apple.application-identifier"
TEAM = "com.apple.developer.team-identifier"
BOOKMARK = "com.apple.security.files.bookmarks.app-scope"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def entitlements(profile, identity, original, now):
    require(original == {} or (set(original) == {BOOKMARK} and original[BOOKMARK] is True),
            "unsupported source host entitlements")
    require(isinstance(profile, dict), "expected a profile dictionary")
    teams = profile.get("TeamIdentifier")
    require(isinstance(teams, list) and len(teams) == 1 and isinstance(teams[0], str)
            and re.fullmatch(r"[A-Z0-9]{10}", teams[0]), "expected one team")
    team = teams[0]
    require(profile.get("ApplicationIdentifierPrefix") == [team], "unsupported legacy App ID prefix")
    require(isinstance(profile.get("Platform"), list) and "OSX" in profile["Platform"], "not a Mac profile")
    for key in ("CreationDate", "ExpirationDate"):
        require(isinstance(profile.get(key), datetime.datetime), "missing profile validity dates")
    require(profile["CreationDate"] <= now < profile["ExpirationDate"], "profile outside validity period")
    granted = profile.get("Entitlements", {})
    require(isinstance(granted, dict), "expected a profile entitlement dictionary")
    expected = {APP_ID: team + "." + BUNDLE, TEAM: team}
    require(all(granted.get(k) == v for k, v in expected.items()), "profile must authorize exact host and team")
    require(re.fullmatch(r"[0-9A-F]{40}", identity), "expected a signing certificate SHA-1 fingerprint")
    certificates = profile.get("DeveloperCertificates")
    require(isinstance(certificates, list) and all(isinstance(cert, bytes) and cert for cert in certificates),
            "expected an array of DER certificate data")
    require(any(hashlib.sha1(cert).hexdigest().upper() == identity for cert in certificates), "identity not authorized by profile")
    return {**original, **expected}


def run(*args, **kwargs):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, **kwargs).stdout


def host_entitlements(app):
    raw = run("/usr/bin/codesign", "-d", "--entitlements", "-", "--xml", app)
    return plistlib.loads(raw) if raw else {}


def stage(source, profile, identity, output, plugin_host=False):
    source = source.resolve(strict=True)
    dest = output.parent.resolve(strict=True) / output.name
    require(dest.suffix == ".app" and not os.path.lexists(dest) and source not in dest.parents,
            "expected a new app outside source")
    with tempfile.TemporaryDirectory(prefix=".uipilot-keychain-", dir=dest.parent) as scratch:
        tmp = Path(scratch)
        app = tmp / "UiPilot.app"
        run("/usr/bin/ditto", source, app)
        contents = app / "Contents"
        require(contents.is_dir() and not contents.is_symlink(), "expected regular bundle contents")
        info = plistlib.loads((contents / "Info.plist").read_bytes())
        require(info.get("CFBundleIdentifier") == BUNDLE and info.get("CFBundleExecutable") == "UiPilot_tools",
                "unexpected host bundle")
        embedded = contents / "embedded.provisionprofile"
        require(not os.path.lexists(embedded), "input host already has a provisioning profile")
        if plugin_host:
            for folder, name in [("XPCServices", "PluginRuntime.xpc"), ("Helpers", "UiPilot Plugin Renderer.app")]:
                child = contents / folder / name
                require(child.is_dir() and child.resolve(strict=True) == child, f"missing signed {name}")
        else:
            require(not os.path.lexists(contents / "XPCServices"), "expected ordinary host without XPC services")
        run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
        original = host_entitlements(app)
        supplied = tmp / "input.provisionprofile"
        supplied.write_bytes(profile.read_bytes())
        decoded = plistlib.loads(run("/usr/bin/security", "cms", "-D", "-i", supplied))
        expected = entitlements(decoded, identity, original, datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None))
        valid = run("/usr/bin/security", "find-identity", "-v", "-p", "codesigning").decode()
        require(re.search(r"^\s*\d+\) " + identity + r' "', valid, re.MULTILINE), "no valid matching local identity")
        requirement = f'identifier "{BUNDLE}" and anchor apple generic and certificate leaf[subject.OU] = "{expected[TEAM]}"'
        if plugin_host:
            # Verify the untouched source before running any host diagnostics or renewing its signature.
            run("/usr/bin/codesign", "--verify", "--strict", f"-R={requirement}", app)
        with embedded.open("xb") as handle:
            handle.write(supplied.read_bytes())
        policy = tmp / "entitlements.plist"
        policy.write_bytes(plistlib.dumps(expected))
        run("/usr/bin/codesign", "--force", "--sign", identity, "--preserve-metadata=flags,runtime",
            "--entitlements", policy, app)
        run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
        run("/usr/bin/codesign", "--verify", "--strict", f"-R={requirement}", app)
        require(host_entitlements(app) == expected, "signed entitlements differ")
        prefix = tmp / "cert"
        run("/usr/bin/codesign", "-d", f"--extract-certificates={prefix}", app)
        require(hashlib.sha1((tmp / "cert0").read_bytes()).hexdigest().upper() == identity,
                "unexpected signed leaf certificate")
        if plugin_host:
            executable = contents / "MacOS/UiPilot_tools"
            checks = [
                ("--plugin-runtime-preflight", {"status": "eligibleNotConnected", "connectionsCreated": 0}),
                ("--plugin-renderer-preflight", {"status": "eligibleNotStarted", "rendererStarts": 0}),
            ]
            for flag, receipt in checks:
                require(json.loads(run(executable, flag, timeout=120)) == receipt, f"{flag} rejected the signed candidate")
        # Darwin RENAME_EXCL publishes the verified app only if the destination is still absent.
        rename = ctypes.CDLL(None, use_errno=True).renamex_np
        if rename(os.fsencode(app), os.fsencode(dest), 4):
            err = ctypes.get_errno()
            raise OSError(err, os.strerror(err), dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ordinary_app", type=Path)
    parser.add_argument("profile", type=Path)
    parser.add_argument("identity_sha1")
    parser.add_argument("new_app", type=Path)
    parser.add_argument("--plugin-host", action="store_true", help="add the private app identity to a staged same-team XPC and renderer host")
    args = parser.parse_args()
    try:
        stage(args.ordinary_app, args.profile, args.identity_sha1.upper(), args.new_app, args.plugin_host)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, str(error) + "\n")
