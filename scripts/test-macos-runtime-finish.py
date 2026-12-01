"""Exercise the final private frames with real XPC and the product kernel exit watcher."""
from pathlib import Path
import plistlib
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "src-tauri/macos-plugin-runtime"


def bundle(path, identifier, executable, template):
    contents = path / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    info = plistlib.loads(template.read_bytes())
    info.update(CFBundleIdentifier=identifier, CFBundleExecutable=executable)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    return contents / "MacOS" / executable


def run(*args):
    subprocess.run(args, check=True, timeout=30)


def main():
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix="uipilot-finish-") as folder:
        app = Path(folder) / "FinishReceipt.app"
        service = app / "Contents/XPCServices/Terminal.xpc"
        host_bin = bundle(app, "org.uipilot.test.finish-receipt", "FinishReceipt",
                          ROOT / "spikes/macos-xpc-boundary-probe/Host-Info.plist")
        worker = bundle(service, "org.uipilot.test.finish-receipt.service", "Terminal",
                        NATIVE / "Service-Info.plist")
        flags = ["xcrun", "clang", "-fobjc-arc", "-fblocks", "-Wall", "-Wextra", "-Werror",
                 "-framework", "Foundation", NATIVE / "tests/finish_receipt.m"]
        run(*flags, "-DFIXTURE_SERVICE", "-o", worker)
        run(*flags, NATIVE / "exit_watch.c", "-o", host_bin)
        for obj in (service, app):
            run("codesign", "--force", "--options", "runtime", "--sign", "-", obj)
        for mode in ("confirm", "disconnect", "legacy", "extra", "timeout", "confirm"):
            run(host_bin, mode)


if __name__ == "__main__":
    main()
