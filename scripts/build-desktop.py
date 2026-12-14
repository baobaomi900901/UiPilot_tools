#!/usr/bin/env python3
"""Build UiPilot desktop hosts or shared Windows/macOS plugin archives."""
import argparse
from contextvars import ContextVar
from datetime import date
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
from desktop_build_output import BuildOutput
from desktop_editions import EDITIONS, is_development_version, resolve_versions, validate_official_version
from mac_app_receipt import app_receipt, format_app_receipt
from screenshot_artifacts import unpack_component


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "artifacts/packages"
BUILD_OUTPUT = ContextVar("build_output", default=None)


def run(*args, env=None, cwd=None, stage, capture=False):
    cwd = ROOT if cwd is None else cwd
    output = BUILD_OUTPUT.get()
    if sys.platform == "win32" and output is not None and env is None:
        # The Windows job runner requires inherited stdio and environment.
        # Strip release credentials for the lifetime of that child, too.
        from release_batch import build_scope
        with build_scope():
            return (output.capture if capture else output.run)(args, cwd=cwd, stage=stage)
    env = without_secrets(env)
    if capture:
        if output is None:
            return subprocess.check_output(args, cwd=cwd, env=env, text=True)
        return output.capture(args, cwd=cwd, stage=stage, env=env)
    if output is None:
        subprocess.run(args, cwd=cwd, env=env, check=True)
    else:
        output.run(args, cwd=cwd, stage=stage, env=env)



def mac_build_environment():
    env = without_secrets()
    for key in ("UIPILOT_APP_RELEASE_REPO", "UIPILOT_PLUGIN_RELEASE_REPO",
                "UIPILOT_APP_UPDATE_PUBKEY", "UIPILOT_PLUGIN_UPDATE_PUBKEY"):
        if key in env:
            env[key] = env[key].strip()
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


def build_mac(reviewed_app, version, component_mode=None, *, display_version=None):
    display_version = display_version or version
    if component_mode == "reuse" and reviewed_app is None:
        with unpack_component(ROOT, "mac_acc") as (directory, spec):
            return build_mac_host(reviewed_app, version, component_mode,
                                  (directory, spec["files"]["manifest.json"]), display_version=display_version)
    return build_mac_host(reviewed_app, version, component_mode, display_version=display_version)


def build_mac_host(reviewed_app, version, component_mode, bundled_package=None, *,
                   display_version, distribution_staging=None, adhoc_helpers=None):
    cache = ROOT / "artifacts/provider-build/mac-acc"
    current = cache / "current.json"
    source_build = None
    local_runtime = []
    inputs = ["--reviewed-g0-app", reviewed_app] if reviewed_app else []
    if is_development_version(version) or component_mode in ("reuse", "rebuild"):
        config = ROOT / ".uipilot-local.json"
        saved = package.read_json(config) if config.is_file() else {}
        if component_mode == "rebuild":
            checkout = mac_acc_source(ROOT, saved)
            script = checkout / "scripts/build-package.py"
            if not script.is_file():
                raise ValueError(f"找不到 mac_acc 构建脚本：{script}；请设置 UIPILOT_MAC_ACC_ROOT")
            target = cache / uuid4().hex
            print(f"从本机源码编译 mac_acc：{checkout}", flush=True)
            report = json.loads(run("uv", "run", str(script), "screenshot", "--output", str(target),
                                    cwd=checkout, stage="从本机源码编译 Mac ACC", capture=True))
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
        if is_development_version(version):
            archive = os.getenv("UIPILOT_CEF_ARCHIVE") or saved.get("macos_cef_archive")
            cmake = os.getenv("UIPILOT_CMAKE") or saved.get("macos_cmake") or shutil.which("cmake")
            if not archive or not cmake:
                raise ValueError("Mac 插件开发版需要固定版本的 CEF 归档及 CMake。"
                                 "请在 .uipilot-local.json 设置 macos_cef_archive 和 macos_cmake。")
            local_runtime = ["--cef-archive", (ROOT / Path(archive).expanduser()).resolve(strict=True),
                             "--cmake", (ROOT / Path(cmake).expanduser()).resolve(strict=True)]
    env = mac_build_environment()
    parent = distribution_staging or OUTPUT / "macos"
    parent.mkdir(parents=True, exist_ok=True)
    if inputs:
        # The existing builder verifies the upstream manifest, embedded helpers and signature.
        print("嵌入并校验 Mac ACC 元素探测组件（仅供内部使用）", flush=True)
        destination = parent / (f"elements-{display_version}-" + uuid4().hex[:12])
        run(sys.executable, "scripts/build-macos-screenshot-elements.py",
            *inputs, "--output", destination, "--app-version", version, *local_runtime, env=env,
            stage="构建并签名 Mac App 与截图组件")
        if component_mode == "rebuild":
            pending = cache / (source_build["directory"] + ".json")
            try:
                package.write_json(pending, source_build)
                pending.replace(current)
            except OSError as error:
                warning = f"警告：Mac ACC 缓存记录未更新（{error}）。App 已发布：{destination / 'UiPilot_tools.app'}"
                print(warning, file=sys.stderr, flush=True)
                output = BUILD_OUTPUT.get()
                if output is not None:
                    print(warning, file=output.log, flush=True)
        if local_runtime:
            print("可将此 App 拖入「应用程序」后使用。")
        return destination / "UiPilot_tools.app"

    features = "macos-screenshot-preview,macos-find-preview"
    if adhoc_helpers is not None:
        if distribution_staging is None or "UIPILOT_G0_CANDIDATE2_DIR" in env:
            raise ValueError("免证书发布需要独立暂存目录，不能使用离线截图测试数据")
        provider, preview = adhoc_helpers
        env["UIPILOT_G0_PROVIDER_PACKAGE"] = str(provider.directory)
        env["UIPILOT_LOCAL_SCREENSHOT_PINS"] = ",".join((
            package.hash_file(provider.directory / "manifest.json"), provider.binary_sha, preview.binary_sha))
        features = "macos-screenshot-elements,macos-find-preview,macos-update-adhoc"
    elif distribution_staging is not None:
        features += ",macos-plugin-signed-presentation"
    run("node", "scripts/platform-launcher.mjs", "tauri", "build", "--bundles", "app",
        "--features", features,
        "--config", "src-tauri/tauri.macos-screenshot.conf.json",
        "--config", "src-tauri/tauri.macos-find-documents.conf.json",
        "--config", json.dumps({"version": version}), "--", "--locked", env=env, stage="构建并签名 Mac App")
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1",
         "--manifest-path", "src-tauri/Cargo.toml"], cwd=ROOT, env=env)
    bundle = Path(json.loads(metadata)["target_directory"]) / "aarch64-apple-darwin/release/bundle/macos"
    app = bundle / "UiPilot_tools.app"
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        candidate = Path(staging) / app.name
        run("ditto", app, candidate, stage="暂存 Mac App")
        run("node", "scripts/verify-macos-bundle.mjs", "--documents", "--app-version", version, candidate, stage="校验 Mac App")
        destination = parent / (f"UiPilot-{display_version}-" + uuid4().hex[:12] + ".app")
        receipt = mac_app_summary(candidate)
        candidate.rename(destination)
    print(receipt, flush=True)
    build_output = BUILD_OUTPUT.get()
    if build_output is not None:
        print(receipt, file=build_output.log, flush=True)
    return destination


def mac_app_summary(app):
    _, size, digest = app_receipt(app, package.hash_file)
    return format_app_receipt(size, digest)


def menu_targets(host):
    targets = []
    if host == "win32":
        targets.append(("windows", "打包 Windows 程序主体"))
    elif host == "darwin":
        targets.append(("macos", "打包 Mac 程序主体"))
    targets.append(("plugins", "打包插件"))
    if host in ("win32", "darwin"):
        app = "准备发布 Windows Setup" if host == "win32" else "准备发布 Mac 正式版（签名和公证）"
        targets.append(("prepare-app", app))
        if host == "darwin":
            targets.extend([
                ("prepare-adhoc", "准备发布 Mac 免证书版（Ad-hoc，未经 Apple 公证）"),
                ("cloud-setup", "打包 Windows Setup（GitHub Actions，仅下载）"),
                ("prepare-cloud", "准备发布 Windows Setup（云端构建，本机签名）"),
                ("publish-both", "发布 Windows 和 Mac 免证书版（核对后公开）"),
            ])
        targets.extend([("prepare-plugins", "准备发布官方插件"),
                        ("inspect", "检查本地批次附件"), ("publish", "公开已准备的批次"),
                        ("resume", "继续未完成的批次")])
    return targets


def mac_acc_source(root, saved):
    configured = os.getenv("UIPILOT_MAC_ACC_ROOT") or saved.get("mac_acc")
    return (root / Path(configured).expanduser()).resolve() if configured else root.parent / "mac_acc"


def screenshot_choices(root, target, version, *, edition=None):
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
    if target == "macos" and edition != "test" and not is_development_version(version):
        choices.append((None, "普通正式版（仅自由框选）"))
    return choices


def without_secrets(env=None):
    source = os.environ if env is None else env
    return {k: v for k, v in source.items() if k.upper() not in package.RELEASE_SECRETS}


def menu(mode, labels):
    result = subprocess.check_output(
        ["node", "scripts/build-menu.mjs", mode, *labels], cwd=ROOT, text=True, env=without_secrets())
    return json.loads(result)


def select_host_version(current, target, edition=None, override=None):
    if edition is None:
        labels = ["测试版", "正式版"]
        if target == "windows":
            labels.append("正式版 Setup 包")
        choice = menu("edition", labels)
        if choice is None:
            return None
        edition = EDITIONS[choice[0]]
    if edition == "test" or override is not None:
        return edition, override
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
        try:
            return edition, validate_official_version(value)
        except ValueError as error:
            print(error)


def declared_platforms(manifest):
    platforms = manifest.get("supportedPlatforms")
    if (not isinstance(platforms, list) or not platforms
            or any(platform not in ("windows", "macos") for platform in platforms)
            or len(set(platforms)) != len(platforms)):
        raise ValueError(f"{manifest['pluginId']} 的 supportedPlatforms 无效")
    return platforms


def build_plugins(sources):
    archives = {}
    for source in sources:
        manifest = package.manifest(source)
        name = f"{manifest['pluginId']}-{manifest['version']}.uipilot-plugin"
        key = name.casefold()
        if key in archives:
            raise ValueError(f"重复的插件产物名称：{name}")
        archives[key] = (source, name, declared_platforms(manifest))
    run("node", "scripts/build.mjs", cwd=ROOT / "packages/plugin-cli", stage="构建插件 CLI")
    parent = OUTPUT / "desktop-plugins"
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent) as staging:
        stage = Path(staging)
        ready = stage / "verified"
        if sources:
            ready.mkdir()
            checksums = []
            for source, name, platforms in archives.values():
                archive = ready / name
                cli = "packages/plugin-cli/dist/cli.mjs"
                run("node", cli, "pack", source, "--platform", platforms[0], "--output", archive,
                    *(["--profile", "macos-signed"] if platforms[0] == "macos" else []), stage=f"生成插件包 {name}")
                for target in platforms:
                    profile = ["--profile", "macos-signed"] if target == "macos" else []
                    run("node", cli, "validate", archive, "--platform", target, *profile, stage=f"校验插件归档 {name}（{target}）")
                checksums.append(f"{package.hash_file(archive)}  {name}\n")
            (ready / "SHA256SUMS").write_bytes("".join(checksums).encode())
        else:
            run("node", "scripts/desktop-business-archives.mjs", "pack", stage / "shared", stage="生成业务插件归档")
            run(sys.executable, "scripts/package-macos-business-qa.py", stage / "shared", ready, stage="校验业务插件归档")
        summaries = []
        for receipt in (ready / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
            digest, name = receipt.split(maxsplit=1)
            size = (ready / name).stat().st_size
            summaries.append(f"{name} · {size:,} 字节 · SHA256 {digest}")
        destination = parent / ("build-" + stage.name)
        ready.rename(destination)
    output = BUILD_OUTPUT.get()
    for summary in summaries:
        print(summary, flush=True)
        if output is not None:
            print(summary, file=output.log)
    return destination


def main(argv=None):
    if sys.platform == "win32":
        for stream in (sys.stdout, sys.stderr):
            stream.reconfigure(encoding="utf-8", errors="replace", line_buffering=True)
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] in ("cloud-setup", "publish-both", "prepare", "inspect", "publish", "resume"):
        from release_batch import dispatch
        return dispatch(argv, ROOT, build_plugins, menu)
    parser = argparse.ArgumentParser(description="构建 UiPilot 主程序或双平台插件",
                                     epilog="发布操作：cloud-setup、publish-both、prepare、inspect、publish、resume，使用各命令 --help 查看参数")
    parser.add_argument("target", nargs="?", choices=("windows", "macos", "plugins"))
    parser.add_argument("--source", type=Path, help="仅打包此插件目录（包含 plugin.json）")
    parser.add_argument("--reviewed-g0-app", type=Path, help="从已审核的 Mac App 嵌入截图元素探测组件")
    parser.add_argument("--screenshot-components", choices=("reuse", "rebuild"),
                        help="复用现有截图组件，或从当前平台的本地源码重新编译")
    parser.add_argument("--edition", choices=EDITIONS, help="主程序构建类型")
    parser.add_argument("--version", help="正式版或 Setup 使用的三段数字版本")
    parser.add_argument("--verbose", action="store_true", help="显示完整构建日志")
    args = parser.parse_args(argv)
    if args.edition == "test" and args.version is not None:
        parser.error("--version 仅用于 release 或 setup")
    if args.screenshot_components == "rebuild" and args.reviewed_g0_app:
        parser.error("不能同时指定新编译组件和旧 App")

    def check_node():
        node = shutil.which("node")
        if not node or int(subprocess.check_output([node, "-p", "process.versions.node.split('.')[0]"],
                                                   env=without_secrets())) < 22:
            parser.error("请先启用 Node.js 22 或更新版本")

    interactive = args.target is None
    sources = [args.source.resolve()] if args.source else []
    if interactive:
        if not sys.stdin.isatty() or not sys.stderr.isatty():
            parser.error("非交互环境请指定 windows、macos 或 plugins")
        check_node()
        targets = menu_targets(sys.platform)
        choice = menu("target", [label for _, label in targets])
        if choice is None:
            return 0
        args.target = targets[choice[0]][0]
        if args.target not in ("windows", "macos", "plugins"):
            if any(value for key, value in vars(args).items() if key != "target"):
                parser.error("发布操作请使用独立命令，不接受本地构建选项")
            from release_batch import dispatch
            return dispatch(args.target, ROOT, build_plugins, menu)
    if args.target == "plugins" and any(value is not None for value in
                                         (args.edition, args.version, args.screenshot_components)):
        parser.error("--edition、--version 和 --screenshot-components 仅用于主程序")
    if args.target == "macos" and args.edition == "setup":
        parser.error("--edition setup 仅用于 windows")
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
                  f"[{' / '.join(declared_platforms(item))}]" for _, item in entries]
        choices = menu("plugins", labels)
        if choices is None:
            return 0
        sources = [entries[index][0] for index in choices]
    if args.target in ("windows", "macos"):
        current = package.read_json(ROOT / "src-tauri/tauri.conf.json")["version"]
        edition = args.edition
        override = args.version
        if interactive:
            selection = select_host_version(current, args.target, edition, override)
            if selection is None:
                return 0
            edition, override = selection
        else:
            edition = edition or ("setup" if args.target == "windows" else "release")
        if interactive and not args.screenshot_components and not args.reviewed_g0_app:
            options = screenshot_choices(ROOT, args.target, current, edition=edition)
            choice = menu("components", [label for _, label in options])
            if choice is None:
                return 0
            args.screenshot_components = options[choice[0]][0]
        if args.target == "macos" and edition == "test" and not args.reviewed_g0_app:
            args.screenshot_components = args.screenshot_components or "reuse"
        try:
            version, display_version = resolve_versions(
                edition, current, override, day=date.today() if edition == "test" else None)
        except ValueError as error:
            parser.error(str(error))
    if not interactive:
        check_node()
    if not (ROOT / "node_modules/@tauri-apps/cli/package.json").is_file():
        parser.error("请先在仓库根目录运行 npm ci --include=dev")
    if args.target == "windows":
        mode = "setup" if edition == "setup" else "portable"
        component_key = "UIPILOT_SCREENSHOT_COMPONENT_MODE"
        previous = os.environ.get(component_key)
        if args.screenshot_components:
            os.environ[component_key] = args.screenshot_components
        try:
            return package.execute(package.new_run(
                ROOT, mode=mode, app_version=version, edition=edition, display_version=display_version),
                verbose=args.verbose)
        finally:
            if args.screenshot_components:
                if previous is None:
                    os.environ.pop(component_key, None)
                else:
                    os.environ[component_key] = previous
    log_path = OUTPUT / ".runs" / f"{args.target}-{uuid4().hex}" / "run.log"
    log_path.parent.mkdir(parents=True)
    print(f"构建日志：{log_path}", flush=True)
    with log_path.open("w", encoding="utf-8") as log:
        output = BuildOutput(log, args.verbose)
        token = BUILD_OUTPUT.set(output)
        try:
            if args.target == "macos":
                reviewed_app = args.reviewed_g0_app.resolve(strict=True) if args.reviewed_g0_app else None
                summary = f"打包主程序 {edition} {display_version}（{version}）"
                print(summary, flush=True)
                print(summary, file=log, flush=True)
                result = build_mac(reviewed_app, version, args.screenshot_components,
                                   display_version=display_version)
            else:
                result = build_plugins(sources)
            print(f"产物位置：{result}", file=log, flush=True)
        except (OSError, ValueError, subprocess.CalledProcessError, KeyboardInterrupt) as error:
            print(f"构建失败：{error}", file=log)
            output.progress.finish(False)
            raise
        else:
            output.progress.finish(True)
        finally:
            BUILD_OUTPUT.reset(token)
    print(f"构建与校验成功。产物位置：{result}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, EOFError, KeyError, subprocess.SubprocessError) as error:
        label = "发布流程未完成" if len(sys.argv) > 1 and sys.argv[1] in ("publish", "resume") else "构建失败"
        sys.exit(f"{label}：{error}")
    except KeyboardInterrupt:
        sys.exit(130)
