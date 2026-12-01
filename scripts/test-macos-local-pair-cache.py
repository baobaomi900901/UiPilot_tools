"""Run the native LOCAL-QA seal cache against a disposable ad-hoc signed app."""
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile


def run(*args):
    subprocess.run(args, check=True)


def bundle(path, identifier, executable, package_type):
    contents = path / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": identifier, "CFBundleExecutable": executable,
        "CFBundlePackageType": package_type, "CFBundleVersion": "1",
        "UiPilotLocalPluginQA": True,
    }))
    return contents / "MacOS" / executable


with tempfile.TemporaryDirectory(dir=Path.home() / "Library/Caches") as directory:
    work = Path(directory)
    host_id = "com.uipilot.launcher.local-qa"
    host = work / "CacheTest.app"
    binary = bundle(host, host_id, "CacheTest", "APPL")
    service = host / "Contents/XPCServices/PluginRuntime.xpc"
    service_id = host_id + ".plugin-runtime"
    shutil.copy("/usr/bin/true", bundle(service, service_id, "PluginRuntime", "XPC!"))
    resources = host / "Contents/Resources"
    resources.mkdir()
    (resources / "sentinel").write_bytes(b"synthetic test resource")
    for size in [0, (16 << 20) - 1, 16 << 20, (16 << 20) + 19]:
        with (resources / f"range-{size}").open("wb") as file:
            file.truncate(size)
    profile = work / "service.plist"
    profile.write_bytes(plistlib.dumps({
        "com.apple.security.app-sandbox": True,
        "com.apple.security.temporary-exception.files.absolute-path.read-only": [str(host) + "/"],
    }))
    native = Path(__file__).resolve().parents[1] / "src-tauri/macos-plugin-runtime"
    run("xcrun", "clang", "-Werror", "-fobjc-arc", "-fblocks", "-DUIPILOT_RUNTIME_LOCAL_QA",
        native / "tests/local_cache.m", "-framework", "Foundation", "-framework", "Security", "-o", binary)
    run("codesign", "-fs", "-", "--identifier", service_id, "--entitlements", profile, service)
    run("codesign", "-fs", "-", "--identifier", host_id, host)
    run(binary)
