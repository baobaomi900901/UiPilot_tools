"""Prepare immutable Setup or official-plugin batches, then publish by explicit ID."""
import argparse
import base64
from contextlib import contextmanager
from datetime import datetime, timezone
from getpass import getpass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

import github_releases as github
import package
import provider_build
import update_signing
from desktop_editions import validate_official_version

SCRIPTS = Path(__file__).resolve().parent
OFFICIAL = {e["pluginId"]: e["source"] for e in package.read_json(SCRIPTS / "official-plugins.json")
            if "windows" in e["platforms"]}
REPOS = {"app": "UIPILOT_APP_RELEASE_REPO", "plugins": "UIPILOT_PLUGIN_RELEASE_REPO"}
KEYS = {"app": "UIPILOT_APP_UPDATE_PUBKEY", "plugins": "UIPILOT_PLUGIN_UPDATE_PUBKEY"}
MANIFESTS = {"app": "latest.json", "plugins": "plugins.json"}


def parse(text):
    def unique(pairs):
        if len(dict(pairs)) != len(pairs):
            raise ValueError("JSON 字段重复")
        return dict(pairs)
    return json.loads(text, object_pairs_hook=unique)


def required(key):
    value = os.environ.get(key, "").strip()
    if not value:
        raise ValueError(f"请配置 {key}")
    return value


@contextmanager
def build_scope(*, signing=False):
    # Single-threaded launcher. Never serialize credentials into a worker request.
    names = {"GH_TOKEN", "GITHUB_TOKEN", "UIPILOT_PLUGIN_SIGNING_KEY_FILE"}
    if not signing:
        names.update(k for k in os.environ if k.startswith("TAURI_SIGNING_PRIVATE"))
    secrets = {k: os.environ.pop(k) for k in names if k in os.environ}
    try:
        yield
    finally:
        os.environ.update(secrets)


def clean_commit(root):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
    with build_scope():
        if git("status", "--porcelain=v1", "--untracked-files=all", "--", ".", ":(exclude)docs"):
            raise ValueError("发布代码有未提交的变更，请先提交。说明文件请放在仓库外或 docs 下")
        return git("rev-parse", "HEAD")


def batch_path(store, name):
    if not re.fullmatch(r"app-[0-9]+\.[0-9]+\.[0-9]+|plugins-[0-9]{8}-[0-9]{2,}", name):
        raise ValueError("无效批次号")
    return package.ordinary_directory(store / name)


def selection(ids, notes):
    if (not ids or len(set(ids)) != len(ids) or not set(ids) <= OFFICIAL.keys()
            or not isinstance(notes, dict) or set(ids) != set(notes)
            or any(not isinstance(n, str) or not n.strip() for n in notes.values())):
        raise ValueError("请选择不重复的官方插件，并为每个插件提供更新说明")
    return [OFFICIAL[pid] for pid in ids]


def pin(directory, original, expected):
    if package.is_reparse(original) or not original.is_file() or package.hash_file(original) != expected:
        raise ValueError("本次构建产物校验失败")
    destination = directory / original.name
    with original.open("rb") as source, destination.open("xb") as output:
        shutil.copyfileobj(source, output)
    if package.hash_file(destination) != expected:
        raise ValueError("复制后摘要不一致")
    return destination


def archive_identity(path, expected):
    try:
        with zipfile.ZipFile(path) as archive:
            if archive.namelist().count("plugin.json") != 1 or archive.getinfo("plugin.json").file_size > 16777216:
                raise ValueError("插件归档清单异常")
            manifest = parse(archive.read("plugin.json").decode("utf-8-sig"))
    except zipfile.BadZipFile as error:
        raise ValueError("无效的插件归档") from error
    identity = {key: manifest[key] for key in ("pluginId", "version", "minimumHostVersion", "supportedPlatforms")}
    if any(expected.get(k) != v for k, v in identity.items()):
        raise ValueError("归档身份或兼容性与源码不符")
    return identity


def receipt(path):
    return {"size": path.stat().st_size, "sha256": package.hash_file(path)}


def catalog(repo, baseline, **kwargs):
    options = dict(repo=repo, baseline=baseline.decode("utf-8") if baseline is not None else None,
                   publicKey=required(KEYS["plugins"]), **kwargs)
    with build_scope():
        result = subprocess.run(["node", SCRIPTS / "plugin-catalog.mjs"], capture_output=True,
                                input=json.dumps(options).encode("utf-8"), timeout=60)
    if result.returncode:
        raise ValueError("官方插件目录签名或校验失败")
    return result.stdout


def check_version(current, target, label):
    print(f"{label}  {current or '首次'} → {target}")
    if current is not None and tuple(map(int, target.split("."))) <= tuple(map(int, current.split("."))):
        raise ValueError("正式发布版本必须高于线上版本")


def plugin_assets(root, directory, hub, base, raw, args, name, build_plugins):
    sources = [root / item for item in selection(args.plugin, args.notes)]
    previous = parse(catalog(hub.repo, raw)) if raw is not None else {"plugins": []}
    if base and previous["batchId"] != base["tag"]:
        raise ValueError("插件目录批次与 Latest 不符")
    old = {item["pluginId"]: item["version"] for item in previous["plugins"]}
    entries = []
    for pid, source in zip(args.plugin, sources):
        manifest = package.manifest(source)
        if manifest["pluginId"] != pid or "windows" not in manifest["supportedPlatforms"]:
            raise ValueError("插件源码与发布名单不符")
        check_version(old.get(pid), manifest["version"], pid)
        entries.append(manifest)
    with build_scope():
        output = build_plugins(sources)
    sums = {filename: sha for sha, filename in (line.split() for line in
            (output / "SHA256SUMS").read_text(encoding="utf-8").splitlines())}
    changes = []
    for manifest in entries:
        pid = manifest["pluginId"]
        filename = f"{pid}-{manifest['version']}.uipilot-plugin"
        path = pin(directory, output / filename, sums[filename])
        changes.append(dict(archive_identity(path, manifest), **receipt(path), notes=args.notes[pid]))
    wire = catalog(hub.repo, raw, changes=changes, batchId=name, keyFile=required("UIPILOT_PLUGIN_SIGNING_KEY_FILE"))
    (directory / "plugins.json").write_bytes(wire)
    return {pid: old.get(pid) for pid in args.plugin}, changes


def pe_version(path):
    command = ("$v=[Diagnostics.FileVersionInfo]::GetVersionInfo($env:UIPILOT_VERIFY_FILE);"
               "'{0}.{1}.{2}' -f $v.FileMajorPart,$v.FileMinorPart,$v.FileBuildPart")
    return subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command],
                                   env=dict(os.environ, UIPILOT_VERIFY_FILE=str(path)), text=True).strip()


def build_setup(root, directory, version):
    req = package.new_run(root, "setup", app_version=version, edition="setup", display_version=version)
    with build_scope():
        if os.getenv("UIPILOT_SCREENSHOT_COMPONENT_MODE", "reuse") != "reuse":
            raise ValueError("正式发布请使用已提交的截图组件")
        if package.execute(req):
            raise ValueError("Setup 构建失败")
        result = package.read_json(Path(req["runDirectory"]) / "result.json")
        setup = pin(directory, package.verify_result(req, result), result["sha256"])
        config = package.read_json(root / "src-tauri/tauri.conf.json")
        binary = root / "src-tauri/target/release" / (config["mainBinaryName"] + ".exe")
        if pe_version(binary) != version or pe_version(setup) != version:
            raise ValueError("主程序或安装包的文件版本不正确")
    return setup


def app_assets(root, directory, hub, base, raw, args):
    version = validate_official_version(args.version)
    old = validate_official_version(parse(raw)["version"]) if raw is not None else None
    if base and base["tag"] != "v" + old:
        raise ValueError("主程序清单版本与 Latest 不符")
    if not isinstance(args.notes, str) or not args.notes.strip():
        raise ValueError("缺少主程序更新说明")
    check_version(old, version, "Windows Setup")
    setup = build_setup(root, directory, version)
    if not 1 <= setup.stat().st_size <= 1024**3:
        raise ValueError("Setup 超出客户端允许的大小范围")
    with build_scope(signing=True):
        signature = update_signing.sign(setup, version, required(KEYS["app"]),
                                        prompt_password=getattr(args, "prompt_password", False))
    url = f"https://github.com/{hub.repo}/releases/download/v{version}/{setup.name}"
    platform = dict(receipt(setup), url=url, signature=signature)
    package.write_json(directory / "latest.json", {
        "version": version, "notes": args.notes, "pub_date": datetime.now(timezone.utc).isoformat(),
        "platforms": {"windows-x86_64": platform},
    })
    return old, [{"version": version, "notes": args.notes}]


def verify_batch(directory, batch, *, hub=None):
    channel = batch["channel"]
    raw = (directory / MANIFESTS[channel]).read_bytes()
    if len(raw) > github.MANIFEST_LIMIT:
        raise ValueError("更新清单过大")
    if channel == "app":
        manifest = parse(raw)
        version = validate_official_version(manifest["version"])
        entry = manifest["platforms"]["windows-x86_64"]
        name = f"UiPilot_tools_{version}_x64-setup.exe"
        signature = (directory / (name + ".sig")).read_text(encoding="ascii").strip()
        path = directory / name
        if (batch["tag"] != "v" + version or directory.name != "app-" + version
                or batch["entries"] != [{"version": version, "notes": manifest["notes"]}]
                or entry["url"] != f"https://github.com/{batch['repo']}/releases/download/v{version}/{name}"
                or signature != entry["signature"] or any(entry[k] != v for k, v in receipt(path).items())
                or set(batch["assets"]) != {name, name + ".sig", "latest.json"}):
            raise ValueError("主程序清单与发布批次不一致")
        with build_scope():
            update_signing.verify(path, version, required(KEYS[channel]), signature)
    else:
        data = parse(catalog(batch["repo"], raw))
        changes = [e for e in data["plugins"] if e["url"].split("/")[-2] == batch["tag"]]
        expected = {e["pluginId"]: e for e in batch["entries"]}
        assets = {"plugins.json"}
        if (directory.name != batch["tag"] or data["batchId"] != batch["tag"]
                or not changes or len(changes) != len(expected)):
            raise ValueError("目录批次不一致")
        # The verified catalog fixes the repository, tag, file name and digest.
        # A new single-plugin release must not strand users of the other plugins.
        if hub is not None:
            if hub.repo != batch["repo"]:
                raise ValueError("插件仓库已改变")
            for item in data["plugins"]:
                tag, name = item["url"].split("/")[-2:]
                if tag != batch["tag"]:
                    github.check_asset(hub, {"tag_name": tag}, name, item, public=True)
        for item in changes:
            name = item.pop("url").split("/")[-1]
            path = directory / name
            if item != expected.get(item["pluginId"]) or any(item[k] != v for k, v in receipt(path).items()):
                raise ValueError("目录与插件包不一致")
            archive_identity(path, item)
            assets.add(name)
        if assets != set(batch["assets"]):
            raise ValueError("存在未列入目录的附件")


def prepare(root, store, hub, args, build_plugins):
    source = clean_commit(root)
    manifest = MANIFESTS[args.channel]
    base, raw = github.baseline(hub, manifest, args.initialize)
    target = hub.commit("HEAD")
    used = {row["tag_name"] for row in hub.releases()}
    if args.channel == "app":
        version = validate_official_version(args.version)
        name, tag = "app-" + version, "v" + version
    else:
        prefix = datetime.now(timezone.utc).strftime("plugins-%Y%m%d-")
        index = 1
        while f"{prefix}{index:02d}" in used or (store / f"{prefix}{index:02d}").exists():
            index += 1
        name = tag = f"{prefix}{index:02d}"
    destination = batch_path(store, name)
    if tag in used or destination.exists():
        raise ValueError("批次已存在，请使用 resume 或升版")
    with tempfile.TemporaryDirectory(dir=store) as temp:
        directory = Path(temp) / name
        directory.mkdir()
        if args.channel == "app":
            old, entries = app_assets(root, directory, hub, base, raw, args)
        else:
            old, entries = plugin_assets(root, directory, hub, base, raw, args, name, build_plugins)
        if clean_commit(root) != source:
            raise ValueError("打包期间源码提交已改变")
        body = "\n\n".join(f"{e.get('pluginId', 'UiPilot')} {e['version']}\n{e['notes']}" for e in entries)
        batch = dict(phase="built", channel=args.channel, repo=hub.repo, source=source, target=target,
                     baseline=base, tag=tag, manifest=manifest, current=old, entries=entries,
                     body=body, assets={p.name: receipt(p) for p in directory.iterdir()})
        verify_batch(directory, batch)
        github.save(directory, batch)
        directory.rename(destination)
    return destination


def arguments(argv):
    parser = argparse.ArgumentParser(description="准备或发布 Windows 更新")
    actions = parser.add_subparsers(dest="action", required=True)
    channels = actions.add_parser("prepare").add_subparsers(dest="channel", required=True)
    for channel in REPOS:
        p = channels.add_parser(channel)
        p.add_argument("--notes-file", required=True, type=Path)
        p.add_argument("--initialize", action="store_true")
        if channel == "app":
            p.add_argument("--version", required=True)
        else:
            p.add_argument("--plugin", action="append", required=True)
    for action in ("publish", "resume"):
        p = actions.add_parser(action)
        p.add_argument("--batch", required=True)
        if action == "publish":
            p.add_argument("--confirm", action="store_true")
    args = parser.parse_args(argv)
    if args.action == "prepare":
        text = args.notes_file.read_text(encoding="utf-8-sig")
        args.notes = text if args.channel == "app" else parse(text)
    return args


def interactive(choice, root, store, menu):
    if choice in ("publish", "resume"):
        names = sorted(p.parent.name for p in store.glob("*/batch.json"))
        if not names:
            raise ValueError("尚无发布批次")
        rows = menu("batch", names)
        return rows and argparse.Namespace(action=choice, batch=names[rows[0]], confirm=False)
    channel = choice.removeprefix("prepare-")
    args = argparse.Namespace(action="prepare", channel=channel)
    if channel == "app":
        args.version = input("Windows Setup 正式版本：").strip()
        args.notes = input("更新说明：").strip()
    else:
        ids = list(OFFICIAL)
        rows = menu("official", [f"{pid}  {package.manifest(root / OFFICIAL[pid])['version']}" for pid in ids])
        if not rows:
            return None
        args.plugin = [ids[i] for i in rows]
        args.notes = {pid: input(f"{pid} 更新说明：").strip() for pid in args.plugin}
    args.initialize = input("若尚无任何历史发布，是否允许首次初始化？[y/N] ").strip().lower() == "y"
    return args


@contextmanager
def local_settings(root):
    """Scope per-checkout defaults to an explicit release command."""
    path = root / ".uipilot-local.json"
    saved = parse(path.read_text(encoding="utf-8-sig")) if path.is_file() else {}
    if not isinstance(saved, dict):
        raise ValueError("本机配置应为 JSON 对象")
    if "windows_release" not in saved:
        yield
        return
    config = saved["windows_release"]
    if (not isinstance(config, dict) or set(config) != {"app", "plugins", "signing_directory"}
            or not all(isinstance(value, str) and value.strip() for value in config.values())):
        raise ValueError("windows_release 仅接受 app、plugins 和 signing_directory")
    directory = Path(config["signing_directory"]).expanduser()
    if not directory.is_absolute():
        raise ValueError("签名目录必须使用绝对路径或用户主目录")
    defaults = {key: config[channel] for channel, key in REPOS.items()}
    for channel, name in (("app", "app.key.pub"), ("plugins", "plugin.pub")):
        if KEYS[channel] not in os.environ:
            defaults[KEYS[channel]] = (directory / name).read_text(encoding="ascii").strip()
    if not os.environ.get("TAURI_SIGNING_PRIVATE_KEY"):
        defaults["TAURI_SIGNING_PRIVATE_KEY_PATH"] = str(directory / "app.key")
    defaults["UIPILOT_PLUGIN_SIGNING_KEY_FILE"] = str(directory / "plugin.pem")
    added = {key: value for key, value in defaults.items() if key not in os.environ}
    try:
        os.environ.update(added)
        yield
    finally:
        for key in added:
            os.environ.pop(key, None)


def release_config():
    repos = {channel: required(key) for channel, key in REPOS.items()}
    if repos["app"].lower() == repos["plugins"].lower():
        raise ValueError("请为主程序与插件配置不同的发布仓库")
    if not all(re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9_-][A-Za-z0-9_.-]*", r) for r in repos.values()):
        raise ValueError("请检查发布仓库名称")
    app_key, plugin_key = required(KEYS["app"]), required(KEYS["plugins"])
    try:
        _, line = base64.b64decode(app_key, validate=True).splitlines()
        app = base64.b64decode(line, validate=True)
        plugin = base64.b64decode(plugin_key, validate=True)
        if len(app) != 42 or app[:2] != b"Ed" or len(plugin) != 32 or app[10:] == plugin:
            raise ValueError()
    except ValueError:
        raise ValueError("请检查两套独立的更新公钥") from None
    return repos


def dispatch(argv, root, build_plugins, menu):
    store = package.ordinary_directory(root / "artifacts/packages/.releases")
    args = interactive(argv, root, store, menu) if isinstance(argv, str) else arguments(argv)
    if not args:
        return 0
    if sys.platform != "win32":
        raise ValueError("首期仅支持 Windows 发布")
    with local_settings(root):
        return run_release(args, root, store, build_plugins)


def run_release(args, root, store, build_plugins):
    preparing = args.action == "prepare"
    if not preparing:
        directory = batch_path(store, args.batch)
        args.channel = "app" if args.batch.startswith("app-") else "plugins"
    repos = release_config()
    interactive_console = sys.stdin.isatty() and sys.stderr.isatty()
    token = os.environ.get("GH_TOKEN", "").strip()
    if not token and interactive_console:
        token = getpass(f"请输入 {repos[args.channel]} 的 GitHub 发布令牌（不回显）：").strip()
    if not token:
        raise ValueError("请配置 GH_TOKEN")
    hub = github.GitHub(repos[args.channel], token)
    args.prompt_password = interactive_console and preparing and args.channel == "app"
    hub.require_public_repo()
    with provider_build.locked(store / (hub.repo.lower().replace("/", "+") + ".lock")):
        if preparing:
            directory = prepare(root, store, hub, args, build_plugins)
        batch = github.load(directory)
        if batch["repo"] != hub.repo or batch["channel"] != args.channel or batch["manifest"] != MANIFESTS[args.channel]:
            raise ValueError("发布仓库或通道已改变")
        if not preparing:
            verify_batch(directory, batch, hub=hub)
        print(f"批次 {directory.name}")
        print(json.dumps(batch, ensure_ascii=False, indent=2))
        confirm = args.action == "publish"
        if confirm and not args.confirm:
            if not sys.stdin.isatty() or input("将公开全部附件。请输入完整批次号确认：").strip() != directory.name:
                raise ValueError("未确认，不公开发布。非交互发布需显式指定 --confirm")
        try:
            phase = github.advance(hub, directory, batch, confirm)
        except (OSError, ValueError):
            if batch["phase"] in {"public", "switching", "latest"}:
                print(f"版本已公开，本次核验未完成。请勿重复发布。运行 python scripts/build-desktop.py resume --batch {directory.name}")
            raise
        print(("草稿已核验，等待确认" if phase == "draft" else "已核验 Latest 入口") + " " + batch["link"])
    return 0
