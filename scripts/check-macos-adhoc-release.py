"""Exercise a real ad-hoc Mac build with disposable keys and the in-memory release store."""
import os
from pathlib import Path
import plistlib
import subprocess
import sys
from unittest.mock import patch

import github_releases as github
import macos_release as mac
import release_batch as release
from test_cross_platform_release import Delivery


ROOT = Path(__file__).resolve().parents[1]


def check():
    fixture = Delivery()
    try:
        fixture.setUp()
        win = fixture.publish("0.23.4")
        args = release.arguments(["prepare", "app", "--adhoc", "--version", "0.23.5",
                                  "--notes-file", str(ROOT / "docs/releases/macos-0.23.5.md")])
        args.platform = "macos"
        with patch.dict(os.environ, UIPILOT_APP_RELEASE_REPO=fixture.app.repo,
                        UIPILOT_PLUGIN_RELEASE_REPO=fixture.plugins.repo):
            release.release_config()
            directory = release.prepare(ROOT, fixture.store, fixture.app, args, fixture.pack)
            batch = github.load(directory)
            fixture.assertTrue(batch["adhoc"])
            fixture.assertIn(batch["assets"]["UiPilot_0.23.5_aarch64.dmg"]["sha256"], batch["body"])
            fixture.assertEqual(release.advance(fixture.app, directory, batch), "draft")
            release.verify_batch(directory, batch, hub=fixture.app)
            with release.build_scope():
                mac.verify_distribution(ROOT, directory, args.version, adhoc=True)
            fixture.assertEqual(release.advance(fixture.app, directory, batch, True), "latest")
            fixture.assertEqual((win / "latest.json").read_bytes(), (directory / "latest.json").read_bytes())

        scratch = fixture.root / "staged"
        scratch.mkdir()
        app = mac.extract_app(next(directory.glob("*.tar.gz")), scratch)
        command = [app / "Contents/MacOS/UiPilot_tools", "--adhoc-update-preflight"]
        with release.build_scope():
            subprocess.run(command, check=True, timeout=30)
            info = app / "Contents/Info.plist"
            data = plistlib.loads(info.read_bytes())
            data["UiPilotUpdateProfile"] = "invalid"
            info.write_bytes(plistlib.dumps(data))
            subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", "--options", "runtime",
                            "--entitlements", ROOT / "src-tauri/FindDocuments.entitlements", app], check=True)
            fixture.assertEqual(subprocess.run(command, timeout=30).returncode, 3)
        print("免证书版检查通过，已核对 DMG、版本签名、双平台清单及错误模式拒绝。")
    finally:
        fixture.doCleanups()


if __name__ == "__main__":
    if sys.platform != "darwin" or os.uname().machine != "arm64":
        raise SystemExit("需要原生 Apple Silicon Mac")
    check()
