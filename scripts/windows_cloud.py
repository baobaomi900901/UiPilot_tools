"""GitHub-hosted Windows build. The Mac verifies the run and bytes before signing."""
import hashlib
import io
import json
import mmap
import os
import re
import subprocess
import sys
import time
import uuid
import zipfile

import package
import provider_build
import windows_download
import release_batch as release
from desktop_editions import validate_official_version

REPO = "baobaomi900901/UiPilot_tools"
WORKFLOW = ".github/workflows/windows-setup.yml"
LIMIT = 256 * 1024 * 1024


def require(value, message):
    if not value:
        raise ValueError(message)


def request_fields(version, sha, nonce):
    repos = release.release_config()
    require(re.fullmatch("[0-9a-f]{40}", sha) and re.fullmatch("[0-9a-f]{32}", nonce), "无效的构建标识")
    return dict(version=validate_official_version(version), source=sha, request_id=nonce,
                app_repo=repos["app"], plugin_repo=repos["plugins"],
                app_public=release.required(release.KEYS["app"]),
                plugin_public=release.required(release.KEYS["plugins"]))


def inputs_digest(inputs):
    return hashlib.sha256(json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def evidence(inputs, run_id):
    return dict(source=inputs["source"], version=inputs["version"], run=run_id,
                request=inputs["request_id"], inputsSha256=inputs_digest(inputs))


def runner():
    """Entry point inside the read-only Windows job. No signing or release calls."""
    env = os.environ
    require(sys.platform == "win32" and env["GITHUB_REPOSITORY"] == REPO
            and env["GITHUB_REF"] == "refs/heads/main" and env["GITHUB_RUN_ATTEMPT"] == "1"
            and env["GITHUB_EVENT_NAME"] == "workflow_dispatch", "需要 Windows Setup 工作流")
    root = package.ROOT
    sha = release.clean_commit(root)
    require(sha == env["GITHUB_SHA"], "源码与运行提交不匹配")
    require(env.get("UIPILOT_SCREENSHOT_COMPONENT_MODE") == "reuse", "云端只允许已提交的截图组件")
    inputs = request_fields(env["SETUP_VERSION"], sha, env["SETUP_REQUEST"])
    version = inputs["version"]
    out = root / "artifacts/packages/cloud-output"
    out.mkdir(parents=True)
    with release.build_scope():
        exe = release.build_setup(root, out, version)
        require(release.clean_commit(root) == sha, "构建期间源码或锁文件发生变化")
        host = root / "src-tauri/target/release" / (package.read_json(root / "src-tauri/tauri.conf.json")["mainBinaryName"] + ".exe")
        provider_build.validate_pe_x64(host)
        with host.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for key in ("app_repo", "plugin_repo", "app_public", "plugin_public"):
                require(data.find(inputs[key].encode()) >= 0, f"Windows 主程序缺少预期配置 {key}")
        require(0 < exe.stat().st_size <= LIMIT, "安装包大小异常")
        report = evidence(inputs, int(env["GITHUB_RUN_ID"]))
        package.write_json(out / "receipt.json", dict(report, **release.receipt(exe)))


def api(path, *, body=None, byte_range=None):
    # Only gh's existing GitHub.com login, independent of the release repository token.
    args = ["gh", "api", "--hostname", "github.com", "-H", "X-GitHub-Api-Version: 2026-03-10",
            f"repos/{REPO}/{path}"]
    if byte_range is not None:
        start, end = byte_range
        args.extend(["-H", f"Range: bytes={start}-{end}"])
    if body is not None:
        args.extend(["--method", "POST", "--input", "-"])
    env = package.build_environment()
    env.pop("GH_DEBUG", None)
    env["GH_PROMPT_DISABLED"] = "1"
    try:
        result = subprocess.run(args, input=json.dumps(body).encode() if body else b"",
                                capture_output=True, timeout=120 if byte_range is not None else 60, env=env)
    except (OSError, subprocess.TimeoutExpired):
        raise OSError("无法完成 GitHub Actions 请求，请核对 gh 登录、网络与工作流运行记录") from None
    if result.returncode:
        raise OSError(f"GitHub Actions 请求失败，请核对 gh 登录、工作流权限及网络：{path}")
    if byte_range is not None:
        return result.stdout
    value = release.parse(result.stdout)
    require(isinstance(value, dict), "GitHub 响应格式异常")
    return value


class FinishedRunError(ValueError):
    """A failed or expired run cannot supply an installer on the next invocation."""


def wait_for_run(run_id, inputs):
    started = time.monotonic()
    deadline = started + 70 * 60
    failures = 0
    title_retries = 3
    while time.monotonic() < deadline:
        try:
            run = api(f"actions/runs/{run_id}")
            failures = 0
        except OSError:
            failures += 1
            if failures >= 4:
                raise
            print(f"查询 Windows 构建失败，10 秒后重试（{failures}/3）", flush=True)
            time.sleep(10)
            continue
        expected = dict(id=run_id, path=WORKFLOW, head_branch="main", head_sha=inputs["source"],
                        event="workflow_dispatch", run_attempt=1,
                        display_title=f"Setup {inputs['version']} · {inputs['request_id']}")
        mismatches = [k for k, v in expected.items() if run.get(k) != v]
        mismatches.extend(k for k in ("head_repository", "repository")
                          if (run.get(k) or {}).get("full_name") != REPO)
        # GitHub can return a queued run before expanding its run-name inputs.
        # Never accept a placeholder title, or retry a different source or run.
        if (mismatches == ["display_title"] and title_retries
                and run.get("status") in ("requested", "waiting", "pending", "queued", "in_progress")):
            title_retries -= 1
            time.sleep(5)
            continue
        require(not mismatches, "工作流来源、提交或运行身份不匹配：" + ", ".join(mismatches))
        if run["status"] == "completed":
            if run["conclusion"] != "success":
                raise FinishedRunError("Windows 构建未成功，请检查 Actions 日志")
            print("Windows 构建成功，正在核对 GitHub 附件", flush=True)
            return
        elapsed = int(time.monotonic() - started)
        status = {"in_progress": "构建中", "queued": "排队中"}.get(run["status"], "等待中")
        print(f"Windows 云端{status}，已等待 {elapsed//60} 分 {elapsed%60} 秒，15 秒后再检查", flush=True)
        time.sleep(15)
    raise TimeoutError("等待 Windows 构建超时，请查看工作流运行记录")


def extract(data, directory, inputs, run_id):
    """Copy exactly one bounded installer, never extract archive paths or execute it."""
    name = release.app_details("windows", inputs["version"])[2]
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        require(sorted(archive.namelist()) == sorted([name, "receipt.json"]), "构建附件列表不匹配")
        require(archive.getinfo("receipt.json").file_size <= 4096
                and 0 < archive.getinfo(name).file_size <= LIMIT, "附件大小异常")
        report = release.parse(archive.read("receipt.json"))
        exe = archive.read(name)
    expected = dict(evidence(inputs, run_id), size=len(exe), sha256=hashlib.sha256(exe).hexdigest())
    require(report == expected and exe.startswith(b"MZ"), "安装包或构建回执与本次请求不符")
    path = directory / name
    with path.open("xb") as output:
        output.write(exe)
    return path


def download(directory, inputs, run_id, cache):
    for attempt in range(4):
        try:
            result = api(f"actions/runs/{run_id}/artifacts")
        except OSError:
            if attempt == 3:
                raise
        else:
            if result["total_count"] or result["artifacts"]:
                break
            if attempt == 3:
                raise FinishedRunError("该构建没有可下载的 Windows 附件")
        print("正在等待 GitHub 返回 Windows 附件信息，5 秒后重试", flush=True)
        time.sleep(5)
    require(result["total_count"] == len(result["artifacts"]) == 1, "需要唯一的 Windows Setup 附件")
    asset = result["artifacts"][0]
    if asset["expired"] is True:
        raise FinishedRunError("Windows 构建附件已过期")
    require(asset["name"] == f"windows-setup-{run_id}" and asset["expired"] is False
            and type(asset["id"]) is int and asset["id"] > 0
            and type(asset["size_in_bytes"]) is int and 0 < asset["size_in_bytes"] <= LIMIT + 65536
            and isinstance(asset.get("digest"), str) and re.fullmatch(r"sha256:[a-f0-9]{64}", asset["digest"]),
            "云端附件大小、摘要或身份异常")
    raw = windows_download.fetch(api, cache, asset)
    try:
        return extract(raw, directory, inputs, run_id)
    except zipfile.BadZipFile:
        raise ValueError("GitHub 附件损坏") from None


def get_run(state, inputs):
    # Record the nonce before dispatch. A timeout can mean GitHub accepted the POST.
    if state.exists():
        require(not state.is_symlink() and state.is_file() and state.stat().st_size < 4096,
                "Windows 构建记录异常")
        saved = release.parse(state.read_bytes())
        require(isinstance(saved, dict) and isinstance(saved.get("request"), str) and "run" in saved,
                "Windows 构建记录格式异常")
        inputs["request_id"] = saved["request"]
        run_id = saved["run"]
        require(re.fullmatch(r"[a-f0-9]{32}", inputs["request_id"])
                and saved == evidence(inputs, run_id), "Windows 构建记录与请求不匹配")
        if run_id is None:
            result = api("actions/workflows/windows-setup.yml/runs?branch=main&event=workflow_dispatch"
                         f"&head_sha={inputs['source']}&per_page=100")
            title = f"Setup {inputs['version']} · {inputs['request_id']}"
            matches = [run["id"] for run in result["workflow_runs"] if run["display_title"] == title]
            require(len(matches) == 1, f"请在 Actions 核对 {title}，暂时无法唯一定位。"
                    f"确认请求未创建构建后，可移走 {state} 再试")
            run_id = matches[0]
        print("继续原 Windows 构建，重新核对来源、版本和附件", flush=True)
    else:
        windows_download.atomic_write(state, json.dumps(evidence(inputs, None)).encode())
        print(f"正在请求 Windows 云端构建，版本 {inputs['version']}，main {inputs['source'][:12]}", flush=True)
        response = api("actions/workflows/windows-setup.yml/dispatches", body={"ref": "main", "inputs": inputs})
        run_id = response.get("workflow_run_id")
    require(type(run_id) is int and run_id > 0, "未取得工作流运行 ID，停止本次构建")
    windows_download.atomic_write(state, json.dumps(evidence(inputs, run_id)).encode())
    return run_id


def build(root, directory, version):
    with release.build_scope():
        sha = release.clean_commit(root)
        inputs = request_fields(version, sha, uuid.uuid4().hex)
        require(api("commits/main")["sha"] == sha, "请先将当前提交同步到源码仓库 main")
        # One request per commit, version, repository pair and public-key pair.
        key = inputs_digest(dict(inputs, request_id=""))
        cache = package.ordinary_directory(root / "artifacts/packages/.windows-cloud" / f"{version}-{key}")
        cache.mkdir(mode=0o700, parents=True, exist_ok=True)
        state = cache / "request.json"
        with provider_build.locked(cache / "build.lock"):
            try:
                run_id = get_run(state, inputs)
                print(f"Windows 构建 https://github.com/{REPO}/actions/runs/{run_id}", flush=True)
                wait_for_run(run_id, inputs)
                setup = download(directory, inputs, run_id, cache)
            except FinishedRunError as error:
                state.unlink(missing_ok=True)
                raise ValueError(f"{error}。重新执行将创建新的构建。") from None
            except (OSError, KeyboardInterrupt):
                print(f"重新选择原菜单并输入版本 {version} 可继续 Windows 构建，无需另选发布批次。", flush=True)
                raise
        require(release.clean_commit(root) == sha, "构建期间本地源码发生变化")
        require(api("commits/main")["sha"] == sha, "原 Windows 构建与远端 main 提交已不同，请先同步源码")
        print(f"已核对 Windows Setup {sha} · SHA-256 {package.hash_file(setup)}", flush=True)
        return setup


if __name__ == "__main__":
    runner()
