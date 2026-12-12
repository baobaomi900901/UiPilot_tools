#!/usr/bin/env python3
"""Build a separate, offline signed-update rehearsal. No remote operations."""
import json
import os
from pathlib import Path
import plistlib
import runpy
import shutil
import subprocess
import tempfile
from unittest.mock import patch
from uuid import uuid4

import macos_release
import package
import update_signing

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts/packages/macos"
NAME = "UiPilot Update Lab"
IDENTIFIER = "com.uipilot.updates.fixture"
MANIFEST = "latest-darwin-aarch64.json"
APP_REPO = "uipilot-test/app"
NEW = "1.0.1"
OLD = "1.0.0"


def run(*args, **options):
    return subprocess.run(args, cwd=ROOT, check=True, stdin=subprocess.DEVNULL, **options)


def build_app(env, version, destination, feed):
    config = {"version": version, "identifier": IDENTIFIER, "productName": NAME}
    run("node", "scripts/platform-launcher.mjs", "tauri", "build", "--bundles", "app",
        "--features", "macos-update-fixture", "--config", "src-tauri/tauri.macos-internal.conf.json",
        "--config", json.dumps(config), "--", "--locked", env=env)
    base = Path(env["CARGO_TARGET_DIR"]) / "aarch64-apple-darwin/release/bundle/macos"
    run("/usr/bin/ditto", base / (NAME + ".app"), destination)
    info = plistlib.loads((destination / "Contents/Info.plist").read_bytes())
    if info["CFBundleShortVersionString"] != version or info["CFBundleIdentifier"] != IDENTIFIER:
        raise ValueError("隔离测试 App 身份不匹配")
    shutil.copytree(feed, destination / "Contents/Resources/UpdateFixture")
    run("/usr/bin/codesign", "--force", "--sign", "-", "--identifier", IDENTIFIER, destination)
    run("/usr/bin/codesign", "--verify", "--strict", "--deep", destination)
    return info["CFBundleExecutable"]


def prepare(root, work, stage, env):
    import macos_update_demo_plugins
    feed = work / "feed"
    initial = stage / "仅供验收版导入的示例插件"
    keys = work / "keys"
    plugin_work = work / "plugins"
    for path in (feed, initial, keys, plugin_work):
        path.mkdir(mode=0o700)
    private = keys / "temporary.key"
    run("node", update_signing.CLI, "signer", "generate", "--ci", "-w", private, capture_output=True)
    public = (keys / "temporary.key.pub").read_text().strip()
    plugin_public = macos_update_demo_plugins.build(root, plugin_work, feed, initial)
    for plugin in initial.glob("*.uipilot-plugin"):
        shutil.copyfile(plugin, feed / ("manual-" + plugin.name))
    env.update(UIPILOT_APP_UPDATE_PUBKEY=public, UIPILOT_PLUGIN_UPDATE_PUBKEY=plugin_public,
               UIPILOT_APP_RELEASE_REPO=APP_REPO, UIPILOT_PLUGIN_RELEASE_REPO="uipilot-test/plugins")
    (feed / MANIFEST).write_text(json.dumps({"version": NEW}))
    app = work / macos_release.APP
    build_app(env, NEW, app, feed)
    archive = feed / f"UiPilot_{NEW}_aarch64.app.tar.gz"
    macos_release.archive_app(app, archive)
    with patch.dict(os.environ, TAURI_SIGNING_PRIVATE_KEY_PATH=str(private)):
        sig = update_signing.sign(archive, NEW, public)
    Path(str(archive) + ".sig").unlink()
    package.write_json(feed / MANIFEST, {
        "version": NEW, "notes": "隔离升级测试。更新后请检查原安装目录、设置和示例插件是否保留。此包仅在本机使用。",
        "platforms": {"darwin-aarch64": {"url": f"https://github.com/{APP_REPO}/releases/download/macos-v{NEW}/{archive.name}",
            "signature": sig, "size": archive.stat().st_size, "sha256": package.hash_file(archive)}}})
    source = stage / (NAME + ".app")
    exe = build_app(env, OLD, source, feed)
    run(source / "Contents/MacOS" / exe, "--verify-isolated-update", timeout=120)
    (stage / "验收说明.txt").write_text(
        "先将 UiPilot Update Lab.app 拖到本地目录，打开复制出的 App。不要直接从映像运行。\n"
        "仅在 Update Lab 内导入同目录的示例插件。它们使用测试身份和密钥，仅用于测试插件管理，不能作为正式插件使用。\n"
        "可先修改示例设置，再到插件页检查更新。逐个选择「切换到官方版本」，下载完成点「查看更新」并逐项授权。番茄钟演示同版本切源。\n"
        "通用页可检查更新，选择稍后或安装并重启。主程序从 1.0.0 升至 1.0.1，更新内容内置，无需联网。\n"
        "仅限 Apple Silicon 本机验收，未做 Developer ID 签名或公证。", encoding="utf-8")
    (stage / "Applications").symlink_to("/Applications")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    clean = {k: v for k, v in os.environ.items()
             if k.upper() not in package.RELEASE_SECRETS | {"TAURI_CONFIG", "TAURI_CONFIG_PATH"}
             and not k.upper().startswith(("APPLE_", "UIPILOT_", "TAURI_SIGNING_"))}
    with patch.dict(os.environ, clean, clear=True), tempfile.TemporaryDirectory(dir=OUT) as raw:
        env = runpy.run_path(str(ROOT / "scripts/build-desktop.py"))["mac_build_environment"]()
        env["CARGO_TARGET_DIR"] = str(Path.home() / "Library/Caches/UiPilotBuild/target-update-fixture")
        work = Path(raw).resolve()
        stage = work / "image"
        stage.mkdir()
        prepare(ROOT, work, stage, env)
        image = work / "UpdateLab.dmg"
        run("/usr/bin/hdiutil", "create", "-volname", NAME, "-format", "UDZO", "-fs", "HFS+",
            "-srcfolder", stage, image)
        run("/usr/bin/hdiutil", "verify", image)
        mount = work / "mounted"
        mount.mkdir()
        run("/usr/bin/hdiutil", "attach", image, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount)
        try:
            run("/usr/bin/codesign", "--verify", "--strict", "--deep", mount / (NAME + ".app"))
        finally:
            run("/usr/bin/hdiutil", "detach", mount)
        dest = OUT / f"UiPilot-Update-Lab-arm64-{uuid4().hex[:8]}.dmg"
        image.rename(dest)
        print(dest, package.hash_file(dest))


if __name__ == "__main__":
    main()
