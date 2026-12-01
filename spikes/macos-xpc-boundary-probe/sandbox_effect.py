"""Explicit headless App Sandbox calibration; run on an arm64 Mac."""
import json
from pathlib import Path
import plistlib
from contextlib import contextmanager
import secrets
import shutil
import socket
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ENTITLEMENTS = HERE.parents[1] / "src-tauri/macos-plugin-runtime/Service.entitlements"


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, timeout=60).stdout


@contextmanager
def fixture_directory():
    fixture = Path("/Users/Shared") / ("uipilot-sandbox-" + secrets.token_hex(12))
    fixture.mkdir(mode=0o700)
    try:
        yield fixture
    finally:
        shutil.rmtree(fixture)


def main():
    with tempfile.TemporaryDirectory(dir="/private/tmp") as build, \
            fixture_directory() as fixture, \
            socket.socket() as server:
        identifier = "org.uipilot.spike.sandbox-effect-calibration"
        bundle = Path(build) / "Control.app"
        exe = bundle / "Contents/MacOS/Calibration"
        exe.parent.mkdir(parents=True)
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleExecutable": exe.name, "CFBundleIdentifier": identifier,
            "CFBundlePackageType": "APPL", "CFBundleVersion": "1",
        }))
        run("xcrun", "clang", "-arch", "arm64", "-Wall", "-Wextra", "-Werror",
            "-I", ENTITLEMENTS.parent, ENTITLEMENTS.parent / "sandbox_smoke.c",
            HERE / "native/sandbox_effect.c", "-o", exe)
        sandbox = Path(build) / "Sandbox.app"
        shutil.copytree(bundle, sandbox)
        sentinel = Path(fixture) / "sentinel"
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(2)
        for app, restricted in [(bundle, False), (sandbox, True)]:
            binary = app / "Contents/MacOS/Calibration"
            label = "sandbox" if restricted else "control"
            rights = ["--entitlements", ENTITLEMENTS] if restricted else []
            run("codesign", "-f", "-s", "-", "--identifier", identifier,
                "--options", "runtime", *rights, app)
            run("codesign", "--verify", "--strict", binary)
            details = subprocess.run(["codesign", "-dv", "--verbose=4", binary], check=True,
                                     capture_output=True, timeout=10).stderr
            if b"(adhoc,runtime)" not in details or run("lipo", "-archs", binary).strip() != b"arm64":
                raise SystemExit("unexpectedSignatureOrArchitecture")
            raw = run("codesign", "-d", "--entitlements", ":-", binary)
            actual = plistlib.loads(raw) if raw else {}
            expected = {"com.apple.security.app-sandbox": True} if restricted else {}
            if actual.keys() != expected.keys() or any(actual[k] is not v for k, v in expected.items()):
                raise SystemExit("unexpectedEntitlements")
            sentinel.write_bytes(b"seed")
            proc = subprocess.run([binary, sentinel, str(server.getsockname()[1])],
                                  capture_output=True, timeout=5)
            if proc.returncode:
                print(json.dumps({"variant": label, "exit": proc.returncode, "receipt": False, "sandboxDiagnostic": b"sandbox" in proc.stderr.lower()}))
                return 3
            receipt = json.loads(proc.stdout)
            print(json.dumps({"variant": label, **{k: receipt[k] for k in ("read", "write", "loopback")}}))
            verdict = "denied" if restricted else "allowed"
            if receipt != dict.fromkeys(("read", "write", "loopback"), verdict):
                return 1
            if sentinel.read_bytes() != (b"seed" if restricted else b"seed!"):
                return 1
            if not restricted:
                conn, _ = server.accept()
                conn.close()
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
