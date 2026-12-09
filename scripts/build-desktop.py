#!/usr/bin/env python3
"""Build UiPilot desktop hosts or shared Windows/macOS plugin archives."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from uuid import uuid4

import package
import provider_build
from screenshot_artifacts import unpack_component


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "artifacts/packages"


def run(*args, env=None):
    subprocess.run(args, cwd=ROOT, env=env, check=True)


def mac_build_environment():
    env = os.environ.copy()
    cache = Path.home() / "Library/Caches/UiPilotBuild"
    original_path = env.setdefault("PATH", os.defpath)
    cargo_home = Path(env.get("CARGO_HOME") or Path.home() / ".cargo")
    for directory in (None, cargo_home / "bin", cache / "toolchain/bin"):
        if directory is not None:
            if not all(os.access(directory / tool, os.X_OK) for tool in ("rustc", "cargo")):
                continue
            env["PATH"] = str(directory) + os.pathsep + original_path
        if not all(shutil.which(tool, path=env["PATH"]) for tool in ("rustc", "cargo")):
            continue
        compiler = subprocess.run(["rustc", "-vV"], cwd=ROOT, env=env, text=True, capture_output=True)
        if compiler.returncode or "host: aarch64-apple-darwin" not in compiler.stdout.splitlines():
            continue
        if subprocess.run(["cargo", "-V"], cwd=ROOT, env=env, capture_output=True).returncode:
            continue
        if directory == cache / "toolchain/bin":
            if (cache / "cargo").is_dir():
                env.setdefault("CARGO_HOME", str(cache / "cargo"))
            env.setdefault("CARGO_TARGET_DIR", str(cache / "target"))
        print(f"使用 Mac 原生 Rust：{shutil.which('rustc', path=env['PATH'])}", flush=True)
        return env
    raise ValueError("找不到可运行的 aarch64-apple-darwin rustc 和 cargo。"
                     "请启用 rust-toolchain.toml 指定的原生 Rust 工具链后重试。")


def build_mac(reviewed_app, version, component_mode=None):
    if component_mode == "reuse" and reviewed_app is None:
        with unpack_component(ROOT, "mac_acc") as (directory, spec):
            return build_mac_host(reviewed_app, version, component_mode,
                                  (directory, spec["files"]["manifest.json"]))
    return build_mac_host(reviewed_app, version, component_mode)


def build_mac_host(reviewed_app, version, component_mode, bundled_package=None):
    cache = ROOT / "artifacts/provider-build/mac-acc"
    current = cache / "current.json"
    source_build = None
    local_runtime = []
    inputs = ["--reviewed-g0-app", reviewed_app] if reviewed_app else []
    if version.endswith("-dev") or component_mode in ("reuse", "rebuild"):
        config = ROOT / ".uipilot-local.json"
        saved = package.read_json(config) if config.is_file() else {}
        if component_mode == "rebuild":
            checkout = mac_acc_source(ROOT, saved)
            script = checkout / "scripts/build-package.py"
            if not script.is_file():
                raise ValueError(f"找不到 mac_acc 构建脚本：{script}；请设置 UIPILOT_MAC_ACC_ROOT")
            target = cache / uuid4().hex
            print(f"从本机源码编译 mac_acc：{checkout}", flush=True)
            report = json.loads(subprocess.check_output(
                ["uv", "run", str(script), "screenshot", "--output", str(target)], cwd=checkout, text=True))
            if Path(report["output"]).resolve() != target or package.hash_file(target / "manifest.json") != report["manifest_sha256"]:
                raise ValueError("mac_acc 本次构建清单不匹配")
            source_build = {"directory": target.name, "sha256": report["manifest_sha256"]}
        elif not bundled_package and reviewed_app is None and not os.getenv("UIPILOT_REVIEWED_G0_APP") and current.is_file():
            source_build = package.read_json(current)
        if bundled_package:
            directory, receipt = bundled_package
            base = directory / "screenshot"
            inputs = ["--provider", base / "provider", "--hover-preview", base / "hover-preview",
                      "--source-receipt", receipt]
        elif source_build:
            directory = source_build["directory"]
            if not re.fullmatch(r"[0-9a-f]{32}", directory):
                raise ValueError("mac_acc 构建记录无效")
            base = cache / directory / "screenshot"
            inputs = ["--provider", base / "provider", "--hover-preview", base / "hover-preview",
                      "--source-receipt", source_build["sha256"]]
        elif reviewed_app is None:
            explicit = os.environ.get("UIPILOT_REVIEWED_G0_APP")
            packages = saved.get("macos_screenshot_packages")
            if packages and not explicit:
                base = (ROOT / Path(packages).expanduser()).resolve()
                inputs = ["--provider", base / "provider", "--hover-preview", base / "hover-preview"]
            else:
                source = explicit or saved.get("macos_reviewed_g0_app")
                if not source or not (ROOT / Path(source).expanduser()).is_dir():
                    raise ValueError(f"找不到已审核的截图组件来源（{source or '未配置'}）。"
                                     "请检查 .uipilot-local.json 的 macos_screenshot_packages 或 macos_reviewed_g0_app。")
                inputs = ["--reviewed-g0-app", (ROOT / Path(source).expanduser()).resolve(strict=True)]
        if version.endswith("-dev"):
            archive = os.getenv("UIPILOT_CEF_ARCHIVE") or saved.get("macos_cef_archive")
            cmake = os.getenv("UIPILOT_CMAKE") or saved.get("macos_cmake") or shutil.which("cmake")
            if not archive or not cmake:
                raise ValueError("Mac 插件开发版需要固定版本的 CEF 归档及 CMake。"
                                 "请在 .uipilot-local.json 设置 macos_cef_archive 和 macos_cmake。")
            local_runtime = ["--cef-archive", (ROOT / Path(archive).expanduser()).resolve(strict=True),
                             "--cmake", (ROOT / Path(cmake).expanduser()).resolve(strict=True)]
    env = mac_build_environment()
    parent = OUTPUT / "macos"
    parent.mkdir(parents=True, exist_ok=True)
    if inputs:
        # The existing builder verifies the upstream manifest, embedded helpers and signature.
        print("嵌入并校验 Mac ACC 元素探测组件（仅供内部使用）", flush=True)
        destination = parent / (f"elements-{version}-" + uuid4().hex[:12])
        run(sys.executable, "scripts/build-macos-screenshot-elements.py",
            *inputs, "--output", destination, "--app-version", version, *local_runtime, env=env)
        if component_mode == "rebuild":
            pending = cache / (directory + ".json")
            package.write_json(pending, source_build)
            pending.replace(current)
        if local_runtime:
            print("可将此 App 拖入「应用程序」后使用。")
        return destination / "UiPilot_tools.app"

    run("node", "scripts/platform-launcher.mjs", "tauri", "build", "--bundles", "app",
        "--features", "macos-screenshot-preview,macos-find-preview",
        "--config", "src-tauri/tauri.macos-screenshot.conf.json",
        "--config", "src-tauri/tauri.macos-find-documents.conf.json",
        "--config", json.dumps({"version": version}), "--", "--locked", env=env)
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1",
         "--manifest-path", "src-tauri/Cargo.toml"], cwd=ROOT, env=env)
    bundle = Path(json.loads(metadata)["target_directory"]) / "aarch64-apple-darwin/release/bundle/macos"
    app = bundle / "UiPilot_tools.app"
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        candidate = Path(staging) / app.name
        run("ditto", app, candidate)
        run("node", "scripts/verify-macos-bundle.mjs", "--documents", "--app-version", version, candidate)
        destination = parent / (f"UiPilot-{version}-" + uuid4().hex[:12] + ".app")
        candidate.rename(destination)
    return destination


def menu_targets(host):
    targets = []
    if host == "win32":
        targets.append(("windows", "打包 Windows 程序主体"))
    elif host == "darwin":
        targets.append(("macos", "打包 Mac 程序主体"))
    return targets + [("plugins", "打包插件")]


def mac_acc_source(root, saved):
    configured = os.getenv("UIPILOT_MAC_ACC_ROOT") or saved.get("mac_acc")
    return (root / Path(configured).expanduser()).resolve() if configured else root.parent / "mac_acc"


def screenshot_choices(root, target, version):
    if target == "macos":
        config = root / ".uipilot-local.json"
        saved = package.read_json(config) if config.is_file() else {}
        component = "mac_acc"
        can_rebuild = (mac_acc_source(root, saved) / "scripts/build-package.py").is_file()
    else:
        component = "rust_uia"
        source = provider_build.source_root(root)
        can_rebuild = (source / "Cargo.toml").is_file() and (source / "src/main.rs").is_file()

    choices = [("reuse", f"复用仓库内的 {component} 截图组件")]
    if can_rebuild:
        choices.append(("rebuild", f"从本机源码重新编译并嵌入 {component}"))
    if target == "macos" and not version.endswith("-dev"):
        choices.insert(0, (None, "普通正式版（仅自由框选）"))
    return choices


def menu(mode, labels):
    result = subprocess.check_output(
        ["node", "scripts/build-menu.mjs", mode, *labels], cwd=ROOT, text=True)
    return json.loads(result)


def select_host_version(current):
    choice = menu("edition", [f"测试版（{current}-dev）", "正式版"])
    if choice is None:
        return None
    if choice == [0]:
        return current + "-dev"
    print(f"当前主程序版本：{current}")
    while True:
        try:
            value = input(f"请输入正式版版本号（回车使用 {current}，q 取消）：").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            return None
        if value.lower() == "q":
            return None
        value = value or current
        if (re.fullmatch(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}", value)
                and all(int(part) <= 65535 for part in value.split("."))):
            return value
        print("请输入三段数字，如 0.22.2，每段为 0–65535 且无多余的前导零。")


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
    parser.add_argument("--screenshot-components", choices=("reuse", "rebuild"),
                        help="复用现有截图组件，或从当前平台的本地源码重新编译")
    args = parser.parse_args()
    interactive = args.target is None
    sources = [args.source.resolve()] if args.source else []
    if interactive:
        if not sys.stdin.isatty() or not sys.stderr.isatty():
            parser.error("非交互环境请指定 windows、macos 或 plugins")
        if not shutil.which("node"):
            parser.error("请先安装 Node.js 22 或更新版本")
        targets = menu_targets(sys.platform)
        choice = menu("target", [label for _, label in targets])
        if choice is None:
            return 0
        args.target = targets[choice[0]][0]
    if args.screenshot_components and args.target == "plugins":
        parser.error("--screenshot-components 仅用于主程序")
    if args.screenshot_components == "rebuild" and args.reviewed_g0_app:
        parser.error("不能同时指定新编译组件和旧 App")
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
    if args.target in ("windows", "macos"):
        version = package.read_json(ROOT / "src-tauri/tauri.conf.json")["version"]
        if interactive:
            version = select_host_version(version)
            if version is None:
                return 0
            if not args.screenshot_components and not args.reviewed_g0_app:
                options = screenshot_choices(ROOT, args.target, version)
                choice = menu("components", [label for _, label in options])
                if choice is None:
                    return 0
                args.screenshot_components = options[choice[0]][0]
        print(f"开始打包主程序 {version}", flush=True)
    node = shutil.which("node")
    if not node or int(subprocess.check_output([node, "-p", "process.versions.node.split('.')[0]"])) < 22:
        parser.error("请先启用 Node.js 22 或更新版本")
    if not (ROOT / "node_modules/@tauri-apps/cli/package.json").is_file():
        parser.error("请先在仓库根目录运行 npm ci --include=dev")
    if args.target == "windows":
        if args.screenshot_components:
            os.environ["UIPILOT_SCREENSHOT_COMPONENT_MODE"] = args.screenshot_components
        return package.execute(package.new_run(ROOT, "setup", app_version=version), verbose=True)
    if args.target == "macos":
        result = build_mac(args.reviewed_g0_app.resolve(strict=True) if args.reviewed_g0_app else None, version, args.screenshot_components)
    else:
        result = build_plugins(sources, declared_platforms=interactive and not args.source)
    print(f"构建与校验成功。产物位置：{result}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"构建失败：{error}")
