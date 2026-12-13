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


def evidence(inputs, run_id):
    payload = json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode()
    return dict(source=inputs["source"], version=inputs["version"], run=run_id,
                request=inputs["request_id"], inputsSha256=hashlib.sha256(payload).hexdigest())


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


def api(path, *, body=None, binary=False):
    # Only gh's existing GitHub.com login, independent of the release repository token.
    args = ["gh", "api", "--hostname", "github.com", "-H", "X-GitHub-Api-Version: 2026-03-10",
            f"repos/{REPO}/{path}"]
    if body is not None:
        args.extend(["--method", "POST", "--input", "-"])
    env = package.build_environment()
    env.pop("GH_DEBUG", None)
    env["GH_PROMPT_DISABLED"] = "1"
    try:
        result = subprocess.run(args, input=json.dumps(body).encode() if body else b"",
                                capture_output=True, timeout=300 if binary else 60, env=env)
    except (OSError, subprocess.TimeoutExpired):
        raise OSError("无法完成 GitHub Actions 请求，请核对 gh 登录、网络与工作流运行记录") from None
    if result.returncode:
        raise OSError(f"GitHub Actions 请求失败，请核对 gh 登录、工作流权限及网络：{path}")
    if binary:
        return result.stdout
    value = release.parse(result.stdout)
    require(isinstance(value, dict), "GitHub 响应格式异常")
    return value


def wait_for_run(run_id, inputs):
    deadline = time.monotonic() + 70 * 60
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
            require(run["conclusion"] == "success", "Windows 构建未成功，请检查 Actions 日志")
            return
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


def download(directory, inputs, run_id):
    result = api(f"actions/runs/{run_id}/artifacts")
    require(result["total_count"] == len(result["artifacts"]) == 1, "需要唯一的 Windows Setup 附件")
    asset = result["artifacts"][0]
    require(asset["name"] == f"windows-setup-{run_id}" and asset["expired"] is False
            and type(asset["id"]) is int and asset["id"] > 0
            and 0 < asset["size_in_bytes"] <= LIMIT + 65536, "云端附件过期、过大或身份异常")
    raw = api(f"actions/artifacts/{asset['id']}/zip", binary=True)
    require(len(raw) == asset["size_in_bytes"] and asset.get("digest") == "sha256:" + hashlib.sha256(raw).hexdigest(),
            "GitHub 附件摘要不匹配")
    try:
        return extract(raw, directory, inputs, run_id)
    except zipfile.BadZipFile:
        raise ValueError("GitHub 附件损坏") from None


def build(root, directory, version):
    with release.build_scope():
        sha = release.clean_commit(root)
        inputs = request_fields(version, sha, uuid.uuid4().hex)
        require(api("commits/main")["sha"] == sha, "请先将当前提交同步到源码仓库 main")
        response = api("actions/workflows/windows-setup.yml/dispatches", body={"ref": "main", "inputs": inputs})
        run_id = response.get("workflow_run_id")
        require(type(run_id) is int and run_id > 0, "未取得工作流运行 ID，停止本次构建")
        print(f"Windows 构建 https://github.com/{REPO}/actions/runs/{run_id}", flush=True)
        wait_for_run(run_id, inputs)
        setup = download(directory, inputs, run_id)
        require(release.clean_commit(root) == sha, "构建期间本地源码发生变化")
        print(f"已核对 Windows Setup {sha} · SHA-256 {package.hash_file(setup)}")
        return setup


if __name__ == "__main__":
    runner()
