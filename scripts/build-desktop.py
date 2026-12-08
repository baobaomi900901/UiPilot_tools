#!/usr/bin/env python3
"""Build UiPilot desktop hosts or shared Windows/macOS plugin archives."""
import argparse
import json
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
from uuid import uuid4

import package


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "artifacts/packages"


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def build_mac(reviewed_app):
    parent = OUTPUT / "macos"
    parent.mkdir(parents=True, exist_ok=True)
    if reviewed_app:
        # The existing builder verifies the upstream manifest, embedded helpers and signature.
        destination = parent / ("elements-" + uuid4().hex)
        run(sys.executable, "scripts/build-macos-screenshot-elements.py",
            "--reviewed-g0-app", reviewed_app, "--output", destination)
        return destination / "UiPilot_tools.app"

    run("node", "scripts/platform-launcher.mjs", "tauri", "build", "--bundles", "app",
        "--features", "macos-screenshot-preview,macos-find-preview",
        "--config", "src-tauri/tauri.macos-screenshot.conf.json",
        "--config", "src-tauri/tauri.macos-find-documents.conf.json", "--", "--locked")
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1",
         "--manifest-path", "src-tauri/Cargo.toml"], cwd=ROOT)
    bundle = Path(json.loads(metadata)["target_directory"]) / "aarch64-apple-darwin/release/bundle/macos"
    app = bundle / "UiPilot_tools.app"
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        candidate = Path(staging) / app.name
        run("ditto", app, candidate)
        run("node", "scripts/verify-macos-bundle.mjs", "--documents", candidate)
        destination = parent / ("UiPilot-" + uuid4().hex[:12] + ".app")
        candidate.rename(destination)
    return destination


def menu(mode, labels):
    result = subprocess.check_output(
        ["node", "scripts/build-menu.mjs", mode, *labels], cwd=ROOT, text=True)
    return json.loads(result)


def build_plugins(sources, *, declared_platforms=False):
    subprocess.run(["node", "scripts/build.mjs"], cwd=ROOT / "packages/plugin-cli", check=True)
    parent = OUTPUT / "desktop-plugins"
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        stage = Path(staging)
        ready = stage / "verified"
        if sources:
            ready.mkdir()
            checksums = []
            for source in sources:
                manifest = package.manifest(source)
                name = f"{manifest['pluginId']}-{manifest['version']}.uipilot-plugin"
                archive = ready / name
                platforms = manifest["supportedPlatforms"] if declared_platforms else ["windows", "macos"]
                cli = "packages/plugin-cli/dist/cli.mjs"
                run("node", cli, "pack", source, "--platform", platforms[0], "--output", archive,
                    *(["--profile", "macos-signed"] if platforms[0] == "macos" else []))
                for target in platforms:
                    profile = ["--profile", "macos-signed"] if target == "macos" else []
                    run("node", cli, "validate", archive, "--platform", target, *profile)
                checksums.append(f"{package.hash_file(archive)}  {name}\n")
            (ready / "SHA256SUMS").write_bytes("".join(checksums).encode())
        else:
            run("node", "scripts/desktop-business-archives.mjs", "pack", stage / "shared")
            run(sys.executable, "scripts/package-macos-business-qa.py", stage / "shared", ready)
        destination = parent / ("build-" + stage.name)
        ready.rename(destination)
    return destination


def main():
    if sys.platform == "win32":
        for stream in (sys.stdout, sys.stderr):
            stream.reconfigure(encoding="utf-8", errors="replace", line_buffering=True)
    parser = argparse.ArgumentParser(description="构建 UiPilot 主程序或双平台插件")
    parser.add_argument("target", nargs="?", choices=("windows", "macos", "plugins"))
    parser.add_argument("--source", type=Path, help="仅打包此插件目录（包含 plugin.json）")
    parser.add_argument("--reviewed-g0-app", type=Path, help="从已审核的 Mac App 嵌入截图元素探测组件")
    args = parser.parse_args()
    interactive = args.target is None
    sources = [args.source.resolve()] if args.source else []
    if interactive:
        if not sys.stdin.isatty() or not sys.stderr.isatty():
            parser.error("非交互环境请指定 windows、macos 或 plugins")
        if not shutil.which("node"):
            parser.error("请先安装 Node.js 22 或更新版本")
        choice = menu("target", ["打包 Windows 程序主体", "打包 Mac 程序主体", "打包插件"])
        if choice is None:
            return 0
        args.target = ("windows", "macos", "plugins")[choice[0]]
    if args.source and args.target != "plugins":
        parser.error("--source 仅用于 plugins")
    if args.reviewed_g0_app and args.target != "macos":
        parser.error("--reviewed-g0-app 仅用于 macos")
    if args.target == "windows" and sys.platform != "win32":
        parser.error("请在 Windows x64 MSVC 构建环境运行 windows")
    if args.target == "macos" and (sys.platform != "darwin" or platform.machine() != "arm64"):
        parser.error("请在 Apple Silicon Mac 上运行 macos")
    if interactive and args.target == "plugins" and not sources:
        entries = package.plugins(ROOT)
        if not entries:
            parser.error("没有找到可打包的插件")
        labels = [f"{item.get('name', item['pluginId'])}  {item['version']}  "
                  f"[{' / '.join(item['supportedPlatforms'])}]" for _, item in entries]
        choices = menu("plugins", labels)
        if choices is None:
            return 0
        sources = [entries[index][0] for index in choices]
    node = shutil.which("node")
    if not node or int(subprocess.check_output([node, "-p", "process.versions.node.split('.')[0]"])) < 22:
        parser.error("请先启用 Node.js 22 或更新版本")
    if not (ROOT / "node_modules/@tauri-apps/cli/package.json").is_file():
        parser.error("请先在仓库根目录运行 npm ci --include=dev")
    if args.target == "windows":
        return package.execute(package.new_run(ROOT, "setup"), verbose=True)
    if args.target == "macos":
        result = build_mac(args.reviewed_g0_app.resolve(strict=True) if args.reviewed_g0_app else None)
    else:
        result = build_plugins(sources, declared_platforms=interactive and not args.source)
    print(f"构建与校验成功。产物位置：{result}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"构建失败：{error}")
