"""Prepare immutable Windows, macOS or official-plugin batches and publish by explicit ID."""
import argparse
import base64
import hashlib
from contextlib import contextmanager
from datetime import datetime, timezone
from getpass import getpass
import json
import os
import platform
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
OFFICIAL_INDEX = package.read_json(SCRIPTS / "official-plugins.json")
OFFICIAL = {e["pluginId"]: e["source"] for e in OFFICIAL_INDEX}
ALLOWED = {e["pluginId"]: set(e["platforms"]) for e in OFFICIAL_INDEX}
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
    names = {k for k in os.environ if k in package.RELEASE_SECRETS or k.startswith("TAURI_SIGNING_PRIVATE")}
    if signing:
        names = {k for k in names if not k.startswith("TAURI_SIGNING_PRIVATE")}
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
    if not re.fullmatch(r"app-(?:macos-)?[0-9]+\.[0-9]+\.[0-9]+|plugins-[0-9]{8}-[0-9]{2,}", name):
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


def plugin_assets(root, directory, hub, base, raw, mac_raw, args, name, build_plugins):
    sources = [root / item for item in selection(args.plugin, args.notes)]
    originals = {"windows": raw, "macos": mac_raw}
    existing, tags = {}, set()
    for os_name, data in originals.items():
        parsed = parse(catalog(hub.repo, data, platform=os_name)) if data else {"plugins": []}
        existing[os_name] = {e["pluginId"]: e["version"] for e in parsed["plugins"]}
        if data:
            tags.add(parsed["batchId"])
    if base and base["tag"] not in tags:
        raise ValueError("双平台插件目录均不属于 Latest")
    changes_by_platform = {p: [] for p in originals}
    entries = []
    target = getattr(args, "platform", "windows")
    for pid, source in zip(args.plugin, sources):
        manifest = package.manifest(source)
        targets = manifest["supportedPlatforms"] if target == "all" else [target]
        if (manifest["pluginId"] != pid or not targets
                or not set(targets) <= set(manifest["supportedPlatforms"]) & ALLOWED[pid]):
            raise ValueError("插件源码与发布名单或平台不符")
        for os_name in targets:
            check_version(existing[os_name].get(pid), manifest["version"], f"{pid} ({os_name})")
            changes_by_platform[os_name].append(pid)
        entries.append(manifest)
    if not raw and not changes_by_platform["windows"]:
        raise ValueError("首次发布需要 Windows 兼容目录")
    with build_scope():
        output = build_plugins(sources)
    sums = {filename: sha for sha, filename in (line.split() for line in
            (output / "SHA256SUMS").read_text(encoding="utf-8").splitlines())}
    changes = {}
    for manifest in entries:
        pid = manifest["pluginId"]
        filename = f"{pid}-{manifest['version']}.uipilot-plugin"
        path = pin(directory, output / filename, sums[filename])
        changes[pid] = dict(archive_identity(path, manifest), **receipt(path), notes=args.notes[pid])
    for os_name, ids in changes_by_platform.items():
        wire = originals[os_name]
        if ids:
            # Only seed a platform for the first time. Later the two counters and packages are independent.
            seed = raw.decode() if os_name == "macos" and not mac_raw and raw else None
            wire = catalog(hub.repo, wire, platform=os_name, seed=seed, changes=[changes[i] for i in ids],
                           batchId=name, keyFile=required("UIPILOT_PLUGIN_SIGNING_KEY_FILE"))
        if wire:
            (directory / feed("plugins", os_name)).write_bytes(wire)
    return existing, list(changes.values()), changes_by_platform


def feed(channel, platform):
    name = MANIFESTS[channel]
    return github.MAC_FEEDS[name] if platform == "macos" else name


def build_mac(root, directory, version):
    from macos_release import build_update
    return build_update(root, directory, version)


def adhoc_feed(raw):
    profile = parse(raw).get("macosSigning", "developer-id")
    if profile not in ("developer-id", "adhoc-v1"):
        raise ValueError("无法识别 Mac 签名模式")
    return profile == "adhoc-v1"


def check_mac_profile(previous, adhoc):
    if previous and adhoc and not adhoc_feed(previous):
        raise ValueError("已有公证版，禁止切回免证书发布模式")


def app_details(platform, version):
    if platform == "macos":
        return "darwin-aarch64", f"macos-v{version}", f"UiPilot_{version}_aarch64.app.tar.gz"
    return "windows-x86_64", f"v{version}", f"UiPilot_tools_{version}_x64-setup.exe"


def app_assets(root, directory, hub, raw, mac_raw, args):
    version = validate_official_version(args.version)
    platform = getattr(args, "platform", "windows")
    if platform == "macos" and not raw:
        raise ValueError("首次 Mac 发布需要 Windows 兼容清单")
    for os_name, content in (("windows", raw), ("macos", mac_raw)):
        if os_name == platform:
            old = validate_official_version(parse(content)["version"]) if content else None
        elif content:
            (directory / feed("app", os_name)).write_bytes(content)
    if not isinstance(args.notes, str) or not args.notes.strip():
        raise ValueError("缺少主程序更新说明")
    check_version(old, version, platform)
    target, tag, filename = app_details(platform, version)
    adhoc = getattr(args, "adhoc", False)
    if adhoc and platform != "macos":
        raise ValueError("免证书模式仅用于 Mac 主程序")
    if platform == "macos":
        check_mac_profile(mac_raw, adhoc)
    maker = build_mac if platform == "macos" else build_setup
    if adhoc:
        from macos_release import build_adhoc_update
        maker = build_adhoc_update
    cloud = getattr(args, "windows_cloud", False)
    if cloud:
        if platform != "windows":
            raise ValueError("云端构建仅用于 Windows Setup")
        from windows_cloud import build
        maker = build
    if (platform == "macos" or cloud) and not os.getenv("TAURI_SIGNING_PRIVATE_KEY"):
        if not Path(required("TAURI_SIGNING_PRIVATE_KEY_PATH")).is_file():
            raise ValueError("未找到主程序更新私钥，已停止构建和公证")
    with build_scope():
        setup = maker(root, directory, version)
    if setup.name != filename or not 1 <= setup.stat().st_size <= 1024**3:
        raise ValueError("主程序包名称或大小不符合客户端要求")
    with build_scope(signing=True):
        signature = update_signing.sign(setup, version, required(KEYS["app"]),
                                        prompt_password=getattr(args, "prompt_password", False))
    url = f"https://github.com/{hub.repo}/releases/download/{tag}/{filename}"
    entry = dict(receipt(setup), url=url, signature=signature)
    package.write_json(directory / feed("app", platform), {
        "version": version, "notes": args.notes, "pub_date": datetime.now(timezone.utc).isoformat(),
        "platforms": {target: entry},
        **({"macosSigning": "adhoc-v1"} if adhoc else {}),
    })
    return old, [{"version": version, "notes": args.notes}], {platform: [version]}


def app_metadata(raw, platform, repo):
    data = parse(raw)
    version = validate_official_version(data["version"])
    target, tag, name = app_details(platform, version)
    entry = data["platforms"][target]
    if (set(data["platforms"]) != {target} or "url" in data or "signature" in data
            or entry["url"] != f"https://github.com/{repo}/releases/download/{tag}/{name}"
            or type(entry["size"]) is not int or not 1 <= entry["size"] <= 1024**3
            or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"])):
        raise ValueError("主程序清单或固定链接无效")
    return version, tag, name, entry, data["notes"]


def verify_application(directory, batch, raw, platform, changed, hub):
    version, tag, name, entry, notes = app_metadata(raw, platform, batch["repo"])
    files = set()
    if changed:
        path = directory / name
        sig = name + ".sig"
        if (tag != batch["tag"] or batch["changes"][platform] != [version]
                or directory.name != app_batch(platform, version)
                or batch["entries"] != [{"version": version, "notes": notes}]
                or (directory / sig).read_text(encoding="ascii").strip() != entry["signature"]
                or any(entry[k] != v for k, v in receipt(path).items())):
            raise ValueError("主程序清单与发布批次不一致")
        files.update([name, sig])
        if platform == "macos":
            if adhoc_feed(raw) != batch.get("adhoc", False):
                raise ValueError("Mac 批次与清单签名模式不一致")
            files.add(f"UiPilot_{version}_aarch64.dmg")
        with build_scope():
            update_signing.verify(path, version, required(KEYS["app"]), entry["signature"])
    elif hub is not None:
        data = hub.read({"tag_name": tag}, name, entry["size"], public=True)
        with tempfile.TemporaryDirectory() as tmp, build_scope():
            path = Path(tmp) / name
            path.write_bytes(data)
            if any(entry[k] != v for k, v in receipt(path).items()):
                raise ValueError("保留的历史主程序附件与签名清单不一致")
            update_signing.verify(path, version, required(KEYS["app"]), entry["signature"])
    return files


def app_batch(platform, version):
    return ("app-macos-" if platform == "macos" else "app-") + version


def verify_batch(directory, batch, *, hub=None):
    if batch.get("protocol") != 2 or (hub and hub.repo != batch["repo"]):
        raise ValueError("需要本版双平台工具生成的批次，且仓库必须保持一致")
    channel = batch["channel"]
    if channel not in MANIFESTS or batch["manifest"] != MANIFESTS[channel]:
        raise ValueError("批次清单类型不匹配")
    baseline = batch.get("baseline") or {}
    assets, retained = set(), {}
    changes = batch["changes"]
    if (not set(changes) <= {"windows", "macos"} or not any(changes.values())
            or (channel == "app" and len(changes) != 1)):
        raise ValueError("批次平台无效")
    if channel == "plugins":
        expected = {item["pluginId"]: item for item in batch["entries"]}
        if (directory.name != batch["tag"] or set(expected) != {pid for ids in changes.values() for pid in ids}):
            raise ValueError("插件目录批次不一致")
    for os_name, key in (("windows", "sha256"), ("macos", "macSha256")):
        name = feed(channel, os_name)
        changed = changes.get(os_name)
        if os_name == "macos" and not changed and key not in baseline:
            continue
        assets.add(name)
        raw = (directory / name).read_bytes()
        if len(raw) > github.MANIFEST_LIMIT or (not changed and hashlib.sha256(raw).hexdigest() != baseline.get(key)):
            raise ValueError("清单过大或未变更平台的原件被修改")
        if channel == "app":
            assets.update(verify_application(directory, batch, raw, os_name, changed, hub))
            continue
        data = parse(catalog(batch["repo"], raw, platform=os_name))
        if changed and data["batchId"] != batch["tag"]:
            raise ValueError("插件目录 tag 不符")
        included = set()
        for item in data["plugins"]:
            tag, filename = item["url"].split("/")[-2:]
            if tag != batch["tag"]:
                # A shared archive is checked once, but both descriptions must agree.
                if retained.setdefault(item["url"], item) != item:
                    raise ValueError("历史包引用不一致")
                continue
            item.pop("url")
            path = directory / filename
            if item != expected.get(item["pluginId"]) or any(item[k] != v for k, v in receipt(path).items()):
                raise ValueError("目录与插件包不一致")
            archive_identity(path, item)
            included.add(item["pluginId"])
            assets.add(filename)
        if included != set(changed or []):
            raise ValueError("插件目录与选中的发布平台不一致")
    if assets != set(batch["assets"]):
        raise ValueError("存在未列入目录的附件或缺失清单")
    if hub is not None:
        for url, item in retained.items():
            tag, name = url.split("/")[-2:]
            github.check_asset(hub, {"tag_name": tag}, name, item, public=True)


def verify_transition(directory, batch, raw, mac_raw):
    """Never trust an edited local baseline to authorize a stale, still-signed draft."""
    channel, repo = batch["channel"], batch["repo"]
    entries = {e.get("pluginId"): e for e in batch["entries"]}
    for platform, previous in (("windows", raw), ("macos", mac_raw)):
        selected = batch["changes"].get(platform)
        name = feed(channel, platform)
        if not selected:
            preserved = (directory / name).read_bytes() if name in batch["assets"] else None
            if previous != preserved:
                raise ValueError("未变更平台必须原样保留当前线上清单")
            continue
        new = (directory / name).read_bytes()
        if hashlib.sha256(new).hexdigest() != batch["assets"][name]["sha256"]:
            raise ValueError("发布校验期间清单内容已改变")
        if channel == "app":
            if platform == "macos":
                check_mac_profile(previous, adhoc_feed(new))
            old = app_metadata(previous, platform, repo)[0] if previous else None
            check_version(old, app_metadata(new, platform, repo)[0], platform)
        else:
            # Recompute the merge and sequence with the signing tool's pure merge
            # function, without a signing key, including the one-time Mac seed.
            seed = raw.decode() if platform == "macos" and not mac_raw and raw else None
            catalog(repo, previous, platform=platform, batchId=batch["tag"], seed=seed,
                    changes=[entries[pid] for pid in selected], next=new.decode())


def advance(hub, directory, batch, confirm=False):
    return github.advance(hub, directory, batch, confirm, validate_transition=verify_transition)


def prepare(root, store, hub, args, build_plugins):
    source = clean_commit(root)
    manifest = MANIFESTS[args.channel]
    base, raw, mac_raw = github.paired_baseline(hub, manifest, args.initialize)
    platform = getattr(args, "platform", "windows")
    if args.channel == "app":
        if platform not in ("macos", "windows"):
            raise ValueError("主程序发布平台无效")
        tags = {app_metadata(content, os_name, hub.repo)[1]
                for os_name, content in (("windows", raw), ("macos", mac_raw)) if content}
        if base and base["tag"] not in tags:
            raise ValueError("双平台主程序清单均不属于 Latest")
    target = hub.commit("HEAD")
    used = {row["tag_name"] for row in hub.releases()}
    if args.channel == "app":
        version = validate_official_version(args.version)
        name, tag = app_batch(platform, version), app_details(platform, version)[1]
    else:
        prefix = datetime.now(timezone.utc).strftime("plugins-%Y%m%d-")
        index = 1
        while f"{prefix}{index:02d}" in used or (store / f"{prefix}{index:02d}").exists():
            index += 1
        name = tag = f"{prefix}{index:02d}"
    destination = batch_path(store, name)
    if tag in used or destination.exists():
        raise ValueError("批次已存在，请使用 resume。若另一批次已改变基线，请用更高版本重新准备")
    with tempfile.TemporaryDirectory(dir=store) as temp:
        directory = Path(temp) / name
        directory.mkdir()
        if args.channel == "app":
            old, entries, changes = app_assets(root, directory, hub, raw, mac_raw, args)
        else:
            old, entries, changes = plugin_assets(root, directory, hub, base, raw, mac_raw, args, name, build_plugins)
        if clean_commit(root) != source:
            raise ValueError("打包期间源码提交已改变")
        body = "\n\n".join(f"{e.get('pluginId', 'UiPilot')} {e['version']}\n{e['notes']}" for e in entries)
        batch = dict(phase="built", protocol=2, changes=changes, channel=args.channel, repo=hub.repo, source=source, target=target,
                     baseline=base, tag=tag, manifest=manifest, current=old, entries=entries,
                     body=body, assets={p.name: receipt(p) for p in directory.iterdir()})
        if args.channel == "app" and getattr(args, "adhoc", False):
            batch["adhoc"] = True
            image = f"UiPilot_{args.version}_aarch64.dmg"
            batch["body"] += ("\n\nMac 免证书版，未经 Apple 公证。请确认下载来源和摘要后再安装。"
                              "依赖 Apple 团队身份的插件暂不能运行。"
                              f"\n\n{image} SHA-256 `{batch['assets'][image]['sha256']}`")
        verify_batch(directory, batch, hub=hub)
        github.save(directory, batch)
        directory.rename(destination)
    return destination


def arguments(argv):
    parser = argparse.ArgumentParser(description="准备、检查和发布 Windows 或 macOS 更新")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("cloud-setup").add_argument("--version", required=True)
    both = actions.add_parser("publish-both")
    both.add_argument("--version", required=True)
    both.add_argument("--windows-notes", required=True, type=Path)
    both.add_argument("--macos-notes", required=True, type=Path)
    both.add_argument("--confirm", action="store_true", help="明确授权公开两端及更新 Latest")
    channels = actions.add_parser("prepare").add_subparsers(dest="channel", required=True)
    for channel in REPOS:
        p = channels.add_parser(channel)
        p.add_argument("--notes-file", required=True, type=Path)
        p.add_argument("--initialize", action="store_true")
        if channel == "app":
            p.add_argument("--version", required=True)
            modes = p.add_mutually_exclusive_group()
            modes.add_argument("--adhoc", action="store_true", help="仅 Mac，明确选择未经 Apple 公证的免证书版")
            modes.add_argument("--windows-cloud", action="store_true", help="在 Mac 上请求 Windows 云端构建")
        else:
            p.add_argument("--plugin", action="append", required=True)
            p.add_argument("--platform", choices=("all", "windows", "macos"),
                           help="默认只发布当前平台；all 使用每个插件声明的平台")
    for action in ("inspect", "publish", "resume"):
        p = actions.add_parser(action)
        p.add_argument("--batch", required=True)
        if action == "publish":
            p.add_argument("--confirm", action="store_true")
    args = parser.parse_args(argv)
    if args.action == "publish-both":
        args.channel = "app"
        args.notes = {"windows": args.windows_notes.read_text(encoding="utf-8-sig"),
                      "macos": args.macos_notes.read_text(encoding="utf-8-sig")}
    if args.action == "prepare":
        text = args.notes_file.read_text(encoding="utf-8-sig")
        args.notes = text if args.channel == "app" else parse(text)
    return args


def interactive(choice, root, store, menu):
    if choice in ("inspect", "publish", "resume"):
        names = sorted(p.parent.name for p in store.glob("*/batch.json"))
        if not names:
            raise ValueError("尚无发布批次")
        rows = menu("batch", names)
        return rows and argparse.Namespace(action=choice, batch=names[rows[0]], confirm=False)
    if choice in ("cloud-setup", "publish-both"):
        version = input("发布版本：" if choice == "publish-both" else "Windows Setup 版本：").strip()
        args = argparse.Namespace(action=choice, version=version, channel="app", confirm=False)
        if choice == "publish-both":
            args.notes = {"windows": input("Windows 更新说明：").strip(), "macos": input("Mac 更新说明：").strip()}
        return args
    adhoc, cloud = choice == "prepare-adhoc", choice == "prepare-cloud"
    channel = "app" if adhoc or cloud else choice.removeprefix("prepare-")
    args = argparse.Namespace(action="prepare", channel=channel, adhoc=adhoc, windows_cloud=cloud)
    if channel == "app":
        args.version = input("Mac 正式版本：" if sys.platform == "darwin" and not cloud else "Windows Setup 正式版本：").strip()
        args.notes = input("更新说明：").strip()
    else:
        ids = list(OFFICIAL)
        rows = menu("official", [f"{pid}  {package.manifest(root / OFFICIAL[pid])['version']}" for pid in ids])
        if not rows:
            return None
        args.plugin = [ids[i] for i in rows]
        targets = menu("platform", ["按插件声明的平台发布", "仅 Windows", "仅 macOS"])
        if not targets:
            return None
        args.platform = ("all", "windows", "macos")[targets[0]]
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
    section = "macos_release" if sys.platform == "darwin" and "macos_release" in saved else "windows_release"
    if section not in saved:
        yield
        return
    config = saved[section]
    base = {"app", "plugins", "signing_directory"}
    apple = {"identity": "UIPILOT_MAC_SIGN_IDENTITY", "notary_profile": "UIPILOT_MAC_NOTARY_PROFILE"}
    allowed = base | apple.keys() if section == "macos_release" else base
    if (not isinstance(config, dict) or not base <= set(config) <= allowed
            or not all(isinstance(value, str) and value.strip() for value in config.values())):
        raise ValueError(f"{section} 字段无效，请检查发布手册")
    directory = Path(config["signing_directory"]).expanduser()
    if not directory.is_absolute():
        raise ValueError("签名目录必须使用绝对路径或用户主目录")
    defaults = {key: config[channel] for channel, key in REPOS.items()}
    defaults.update({key: config[k] for k, key in apple.items() if k in config})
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
    if sys.platform not in ("win32", "darwin"):
        raise ValueError("请在 Windows 或 macOS 上发布")
    if getattr(args, "windows_cloud", False) or args.action in ("cloud-setup", "publish-both"):
        if sys.platform != "darwin" or platform.machine() != "arm64":
            raise ValueError("请在 Apple Silicon Mac 使用云端打包和双平台发布")
        args.platform = "windows"
    if args.action == "prepare" and not getattr(args, "platform", None):
        args.platform = "macos" if sys.platform == "darwin" else "windows"
    if getattr(args, "adhoc", False) and sys.platform != "darwin":
        raise ValueError("免证书模式仅用于 Mac 主程序")
    if (args.action == "prepare" and args.channel == "app" and args.platform == "macos"
            and platform.machine() != "arm64"):
        raise ValueError("请在 Apple Silicon Mac 上构建正式主程序")
    with local_settings(root):
        if args.action == "cloud-setup":
            import windows_cloud
            parent = package.ordinary_directory(root / "artifacts/packages/setup")
            parent.mkdir(parents=True, exist_ok=True)
            target = parent / app_details("windows", validate_official_version(args.version))[2]
            if os.path.lexists(target):
                raise ValueError("同名 Setup 已存在，请先移走原文件")
            with tempfile.TemporaryDirectory(dir=parent) as tmp:
                setup = windows_cloud.build(root, Path(tmp), args.version)
                os.link(setup, target)
                print(f"已下载 {target}，未签名或发布")
            return 0
        return run_release(args, root, store, build_plugins)


def run_release(args, root, store, build_plugins):
    preparing = args.action in ("prepare", "publish-both")
    if not preparing:
        directory = batch_path(store, args.batch)
        args.channel = "app" if args.batch.startswith("app-") else "plugins"
    repos = release_config()
    if args.action == "inspect":
        batch = github.load(directory)
        if batch["repo"] != repos[args.channel] or batch["channel"] != args.channel:
            raise ValueError("本地批次与发布配置不匹配")
        github.validate_local(directory, batch)
        verify_batch(directory, batch)
        print(json.dumps(batch, ensure_ascii=False, indent=2))
        print("本地附件、摘要和更新签名核验通过。未查询 GitHub。")
        return 0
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
        if args.action == "publish-both":
            import paired_release
            return paired_release.publish(root, store, hub, args)
        if preparing:
            directory = prepare(root, store, hub, args, build_plugins)
        batch = github.load(directory)
        if batch["repo"] != hub.repo or batch["channel"] != args.channel or batch["manifest"] != MANIFESTS[args.channel]:
            raise ValueError("发布仓库或通道已改变")
        if not preparing:
            github.validate_local(directory, batch)
            verify_batch(directory, batch, hub=hub)
            if args.channel == "app" and batch["changes"].get("macos"):
                from macos_release import verify_distribution
                with build_scope():
                    verify_distribution(root, directory, batch["entries"][0]["version"],
                                        adhoc=batch.get("adhoc", False))
        print(f"批次 {directory.name}")
        print(json.dumps(batch, ensure_ascii=False, indent=2))
        confirm = args.action == "publish"
        if confirm and not args.confirm:
            if not sys.stdin.isatty() or input("将公开全部附件。请输入完整批次号确认：").strip() != directory.name:
                raise ValueError("未确认，不公开发布。非交互发布需显式指定 --confirm")
        try:
            phase = advance(hub, directory, batch, confirm)
        except (OSError, ValueError):
            if batch["phase"] in {"public", "switching", "latest"}:
                print(f"版本已公开，本次核验未完成。请勿重复发布。运行 python scripts/build-desktop.py resume --batch {directory.name}")
            raise
        print(("草稿已核验，等待确认" if phase == "draft" else "已核验 Latest 入口") + " " + batch["link"])
    return 0
