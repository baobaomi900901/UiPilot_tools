"""Validate two signed batches before the first public write. Publish serially."""
import argparse
import sys
import tempfile
from pathlib import Path

import github_releases as github
import release_batch as release


def prepare_step(root, staging, hub, request, platform):
    args = argparse.Namespace(action="prepare", channel="app", platform=platform,
                              version=request.version, notes=request.notes[platform],
                              adhoc=platform == "macos", windows_cloud=platform == "windows",
                              initialize=False, prompt_password=request.prompt_password)
    directory = release.prepare(root, staging, hub, args, None)
    return directory, github.load(directory)


def rebase_mac(hub, windows, mac_dir, mac):
    # Only our verified Windows promotion may intervene. Keep the Mac package,
    # version-bound signature and original Mac baseline unchanged.
    base, raw, previous = github.paired_baseline(hub, "latest.json", False)
    if (not base or base["id"] != windows["releaseId"] or base["tag"] != windows["tag"]
            or base["sha256"] != windows["assets"]["latest.json"]["sha256"]
            or base.get("macSha256") != mac["baseline"].get("macSha256")):
        raise ValueError("Windows 发布后基线异常，已停止 Mac 发布")
    name = "latest.json"
    github.validate_local(mac_dir, mac)
    (mac_dir / name).write_bytes(raw)
    mac["baseline"] = base
    mac["assets"][name] = release.receipt(mac_dir / name)
    release.verify_transition(mac_dir, mac, raw, previous)
    release.verify_batch(mac_dir, mac, hub=hub)
    github.save(mac_dir, mac)


def publish(root, store, hub, request):
    version = release.validate_official_version(request.version)
    if not all(request.notes[p].strip() for p in ("windows", "macos")):
        raise ValueError("请分别填写两端更新说明")
    print("正在核对 GitHub 上两个平台的最新版本及发布记录", flush=True)
    base, win_raw, mac_raw = github.paired_baseline(hub, "latest.json", False)
    release.check_mac_profile(mac_raw, True)
    used = {row["tag_name"] for row in hub.releases()}
    for platform, raw in (("windows", win_raw), ("macos", mac_raw)):
        if release.batch_path(store, release.app_batch(platform, version)).exists():
            raise ValueError("已有同版本批次，请按原批次状态检查或恢复，不能重复双端发布")
        if release.app_details(platform, version)[1] in used:
            raise ValueError("已有同版本远端发布或草稿，请核对原批次")
        if raw:
            release.check_version(release.app_metadata(raw, platform, hub.repo)[0], version, platform)
    # No GitHub Release or draft until both builds have succeeded and the
    # maintainer has reviewed the actual version and checksums.
    with tempfile.TemporaryDirectory(dir=store) as temp:
        staging = Path(temp)
        win_dir, win = prepare_step(root, staging, hub, request, "windows")
        print("Windows 安装包与签名已校验，开始在本机构建 Mac 免证书版", flush=True)
        mac_dir, mac = prepare_step(root, staging, hub, request, "macos")
        if base != win["baseline"] or any(win[k] != mac[k] for k in ("repo", "target", "source", "baseline")):
            raise ValueError("两端源码或发布基线不同，请重新准备")
        print(f"将按 Windows、Mac 免证书版顺序公开到 {hub.repo}，源码 {win['source']}")
        for batch in (win, mac):
            print(batch["tag"], batch["body"])
            for name, asset in batch["assets"].items():
                if name.endswith((".exe", ".tar.gz", ".dmg")):
                    print(name, asset["sha256"])
        confirmation = "both-" + version
        if not request.confirm and (not sys.stdin.isatty()
                or input(f"确认公开两个版本请输入 {confirmation}：").strip() != confirmation):
            raise ValueError("已取消，未创建远端发布批次")
        if release.clean_commit(root) != win["source"]:
            raise ValueError("源码已改变，已取消")
        for folder, batch in ((win_dir, win), (mac_dir, mac)):
            github.validate_local(folder, batch)
            release.verify_batch(folder, batch, hub=hub)
        win_dir = win_dir.rename(store / win_dir.name)
        print(f"开始 Windows 批次 {win_dir.name}，中断后使用原批次恢复。")
        if release.advance(hub, win_dir, win, True) != "latest":
            raise ValueError("Windows 尚未完成，已停止 Mac 发布")
        print("Windows 已核验 Latest 入口", win["link"])
        print("如在 Mac 批次落盘前中断，请单独准备 Mac 版，勿重复发布 Windows。")
        rebase_mac(hub, win, mac_dir, mac)
        mac_dir = mac_dir.rename(store / mac_dir.name)
        print(f"开始 Mac 批次 {mac_dir.name}，中断后使用原批次恢复。")
        if release.advance(hub, mac_dir, mac, True) != "latest":
            raise ValueError("Mac 发布未完成，请核对原批次")
        print("双平台已核验 Latest 入口", mac["link"])
    return 0
