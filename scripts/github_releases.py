"""GitHub Releases adapter and crash-recoverable publication sequence."""
import hashlib
import json
import os
import re
import time
from http.client import IncompleteRead
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit
from urllib.request import build_opener, HTTPRedirectHandler, Request
from uuid import uuid4

import package

MANIFEST_LIMIT = 1024 * 1024
MAC_FEEDS = {"latest.json": "latest-darwin-aarch64.json", "plugins.json": "plugins-macos.json"}
LEDGER = "heads/uipilot-release-ledger"
LATEST_DELAYS = (5, 10, 20, 30, 30, 30, 30, 30)


class SafeRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlsplit(newurl)
        if (req.get_method() != "GET" or target.scheme != "https" or
                target.netloc not in {"github.com", "objects.githubusercontent.com",
                                       "release-assets.githubusercontent.com"}):
            raise ValueError("不允许的 GitHub 重定向")
        return Request(newurl)


class GitHub:
    def __init__(self, repo, token):
        if (not re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9_-][A-Za-z0-9_.-]*", repo)
                or not isinstance(token, str) or not re.fullmatch(r"[!-~]+", token)):
            raise ValueError("请配置发布仓库和 GH_TOKEN")
        self.repo, self.token = repo, token
        self.opener = build_opener(SafeRedirect())

    def request(self, path, *, method="GET", body=None, limit=None, public=False, upload=False,
                allow_missing=False):
        domain = "uploads.github.com" if upload else "api.github.com"
        base = f"https://github.com/{self.repo}" if public else f"https://{domain}/repos/{self.repo}"
        request = Request(base + path, method=method)
        if not public:
            request.add_unredirected_header("Authorization", "Bearer " + self.token)
            request.add_header("Accept", "application/octet-stream" if limit else "application/vnd.github+json")
        if body is not None:
            request.add_header("Content-Type", "application/octet-stream" if upload else "application/json")
            request.data = body if upload else json.dumps(body).encode()
        # A lost write response may mean the release is already public.
        # Only retry reads. Reconcile ambiguous writes via the saved batch.
        attempts = 3 if method == "GET" else 1
        for attempt in range(attempts):
            try:
                with self.opener.open(request, timeout=120) as response:
                    if method == "DELETE" and response.status == 204:
                        return None
                    cap = limit or 8 * 1024 * 1024
                    data = response.read(cap + 1)
                    if len(data) > cap:
                        raise ValueError("GitHub 返回内容超过预期")
                    return data if limit else json.loads(data)
            except HTTPError as exc:
                exc.close()
                if allow_missing and exc.code == 404:
                    return None
                raise OSError(f"GitHub 请求失败 HTTP {exc.code}") from None
            except (URLError, TimeoutError, ConnectionError, IncompleteRead):
                if attempt + 1 == attempts:
                    if method == "GET":
                        raise OSError(f"GitHub 读取失败，已尝试 {attempts} 次：{path or '/'}") from None
                    raise OSError("无法确认 GitHub 写入结果，请使用 resume 核对") from None
                time.sleep(2 ** attempt)

    def require_public_repo(self):
        record = self.request("")
        if (record.get("private") is not False or record.get("visibility") != "public"
                or record.get("full_name", "").lower() != self.repo.lower() or record.get("archived")):
            raise ValueError("目标必须是指定的公开、未归档的发布仓库")

    def latest(self):
        return self.request("/releases/latest", allow_missing=True)

    def releases(self):
        page = 1
        while True:
            rows = self.request(f"/releases?per_page=100&page={page}")
            yield from rows
            if len(rows) < 100:
                break
            page += 1

    def commit(self, ref):
        return self.request("/commits/" + quote(ref, safe=""))["sha"]

    def tag_target(self, tag):
        ref = self.request("/git/ref/tags/" + quote(tag, safe=""), allow_missing=True)
        if ref is None:
            return None
        if ref["ref"] != "refs/tags/" + tag or ref["object"]["type"] != "commit":
            raise ValueError("发现已有的非预期 tag，请人工核对")
        return ref["object"]["sha"]

    def reserve(self, batch):
        """Claim one parent via fast-forward, including across two publishing machines."""
        ref = self.request("/git/ref/" + LEDGER, allow_missing=True)
        payload = json.dumps(batch["assets"], sort_keys=True, separators=(",", ":")).encode()
        owner = {"base": (batch["baseline"] or {}).get("id"), "release": batch["releaseId"],
                 "tag": batch["tag"], "assets": hashlib.sha256(payload).hexdigest()}
        parent = batch["target"]
        if ref is not None:
            if ref["ref"] != "refs/" + LEDGER or ref["object"]["type"] != "commit":
                raise ValueError("发布记录分支异常")
            parent = ref["object"]["sha"]
        commit = self.request("/git/commits/" + parent)
        if ref is not None:
            prior = json.loads(commit["message"])
            if prior == owner:
                return
            if not isinstance(prior, dict) or not owner["base"] or prior.get("release") != owner["base"]:
                raise ValueError("另一批次已占用发布基线，请先恢复原批次并重新准备")
        claim = self.request("/git/commits", method="POST", body={
            "message": json.dumps(owner, sort_keys=True), "tree": commit["tree"]["sha"], "parents": [parent],
        })["sha"]
        if ref is None:
            self.request("/git/refs", method="POST", body={"ref": "refs/" + LEDGER, "sha": claim})
        else:
            self.request("/git/refs/" + LEDGER, method="PATCH", body={"sha": claim, "force": False})
        if self.request("/git/ref/" + LEDGER)["object"]["sha"] != claim:
            raise ValueError("未获发布权，请核对 Latest 和发布记录")

    def create(self, batch):
        return self.request("/releases", method="POST", body={
            "tag_name": batch["tag"], "target_commitish": batch["target"],
            "name": batch["tag"], "draft": True, "body": batch["body"],
        })

    def get(self, rid):
        return self.request(f"/releases/{int(rid)}")

    def upload(self, rid, path):
        self.request(f"/releases/{int(rid)}/assets?name={quote(path.name)}",
                     method="POST", upload=True, body=path.read_bytes())

    def delete_asset(self, asset_id):
        self.request(f"/releases/assets/{int(asset_id)}", method="DELETE")

    def read(self, record, name, size, *, public=False, latest=False):
        if public:
            prefix = "latest/download" if latest else "download/" + quote(record["tag_name"], safe="")
            return self.request(f"/releases/{prefix}/{quote(name, safe='')}", public=True, limit=size)
        asset = next((a for a in record["assets"] if a["name"] == name), None)
        if not asset or asset["state"] != "uploaded":
            raise ValueError(f"草稿附件不完整 {name}")
        return self.request(f"/releases/assets/{int(asset['id'])}", limit=size)

    def change(self, rid, *, latest):
        self.request(f"/releases/{int(rid)}", method="PATCH", body={
            "draft": False, "prerelease": False, "make_latest": "true" if latest else "false",
        })


def save(directory, batch):
    tmp = directory / (uuid4().hex + ".tmp")
    tmp.write_text(json.dumps(batch, ensure_ascii=False, indent=2), encoding="utf-8")
    os.replace(tmp, directory / "batch.json")


def load(directory):
    return json.loads((directory / "batch.json").read_text(encoding="utf-8"))


def baseline(hub, name, initialize, *, own=None):
    record = hub.latest()
    if record is None:
        if not initialize or any(not r["draft"] and r["id"] != own for r in hub.releases()):
            raise ValueError("没有可验证的 Latest。仅首次发布可使用 --initialize")
        return None, None
    data = hub.read(record, name, MANIFEST_LIMIT, public=True, latest=True)
    fixed = hub.read(record, name, MANIFEST_LIMIT, public=True)
    if not data or data != fixed or record["draft"] or record["prerelease"]:
        raise ValueError("Latest 入口与固定附件不一致")
    return {"id": record["id"], "tag": record["tag_name"], "sha256": hashlib.sha256(data).hexdigest()}, data


def paired_baseline(hub, name, initialize, *, own=None):
    """Use the Windows feed as the compatibility anchor. A missing peer is only valid before launch."""
    base, raw = baseline(hub, name, initialize, own=own)
    if not base:
        return None, None, None
    peer = MAC_FEEDS[name]
    record = hub.get(base["id"])
    def carries(item):
        return any(asset["name"] == peer for asset in item["assets"])
    if not carries(record):
        if any(not r["draft"] and not r["prerelease"] and r["id"] != own and carries(r)
               for r in hub.releases()):
            raise ValueError("已发布的 Mac 清单在 Latest 中丢失，请先核对发布记录")
        return base, raw, None
    other = hub.read(record, peer, MANIFEST_LIMIT, public=True)
    if not other or other != hub.read(record, peer, MANIFEST_LIMIT, public=True, latest=True):
        raise ValueError("Mac 清单与固定附件不一致")
    base["macSha256"] = hashlib.sha256(other).hexdigest()
    return base, raw, other


def confirm_latest(hub, batch, *, peer=False):
    """Wait only for known stale CDN bytes. Never retry the promotion itself."""
    name = MAC_FEEDS[batch["manifest"]] if peer else batch["manifest"]
    expected = batch["assets"][name]["sha256"]
    previous = (batch["baseline"] or {}).get("macSha256" if peer else "sha256")
    for delay in (*LATEST_DELAYS, None):
        record = hub.latest()
        if (not record or record["id"] != batch["releaseId"] or record["tag_name"] != batch["tag"]
                or record["draft"] or record["prerelease"]):
            raise ValueError("Latest 切换结果待核对，请使用 resume")
        fixed = hub.read(record, name, MANIFEST_LIMIT, public=True)
        if not fixed or hashlib.sha256(fixed).hexdigest() != expected:
            raise ValueError("固定清单与发布批次不一致")
        data = hub.read(record, name, MANIFEST_LIMIT, public=True, latest=True)
        if data == fixed:
            return
        if not data or hashlib.sha256(data).hexdigest() != previous:
            raise ValueError("Latest 入口与固定附件不一致，请使用 resume 核对")
        if delay is None:
            raise ValueError("Latest 入口仍返回上一批次清单，请稍后使用 resume 核对")
        print(f"Latest 入口仍返回旧清单，{delay} 秒后再次核验。", flush=True)
        time.sleep(delay)


def draft_assets(batch, record):
    if (record["id"] != batch["releaseId"] or record["draft"] is not True
            or record["prerelease"] is not False or record["tag_name"] != batch["tag"]
            or record["target_commitish"] != batch["target"] or record["body"] != batch["body"]):
        raise ValueError("远端草稿身份或内容已改变")
    present = {}
    starter = None
    ids = set()
    for asset in record["assets"]:
        name, asset_id = asset["name"], asset.get("id")
        if (name not in batch["assets"] or name in present or (starter and name == starter[0])
                or type(asset_id) is not int or asset_id <= 0 or asset_id in ids):
            raise ValueError("草稿附件身份异常")
        ids.add(asset_id)
        if (asset.get("state") == "uploaded" and type(asset.get("size")) is int
                and asset["size"] == batch["assets"][name]["size"]):
            present[name] = asset_id
        elif (batch["phase"] == "uploading" and not starter and name not in batch.get("uploaded", [])
              and asset.get("state") == "starter" and type(asset.get("size")) is int and asset["size"] == 0):
            starter = (name, asset_id)
        else:
            raise ValueError(f"草稿附件状态或大小异常 {name}")
    return present, starter


def reconcile_draft(hub, batch, record):
    present, starter = draft_assets(batch, record)
    if starter:
        # A failed POST can leave an empty reservation. Only remove that exact ID
        # while the release is still our draft and all other assets match.
        if not set(batch.get("uploaded", [])).issubset(present):
            raise ValueError("草稿缺少已上传附件，停止清理")
        for name in present:
            check_asset(hub, record, name, batch["assets"][name], False)
        rid = batch["releaseId"]
        if (hub.tag_target(batch["tag"]) not in (None, batch["target"])
                or draft_assets(batch, hub.get(rid)) != (present, starter)):
            raise ValueError("草稿已改变，停止清理未完成的附件")
        hub.delete_asset(starter[1])
        if draft_assets(batch, hub.get(rid)) != (present, None):
            raise ValueError("草稿附件清理结果待核对，请使用 resume")
    return set(present)


def check_asset(hub, record, name, expected, public):
    data = hub.read(record, name, expected["size"], public=public)
    if len(data) != expected["size"] or hashlib.sha256(data).hexdigest() != expected["sha256"]:
        raise ValueError(f"附件核验失败 {name}")


def check_assets(hub, batch, record, public):
    names = [a["name"] for a in record["assets"]]
    if sorted(names) != sorted(batch["assets"]):
        raise ValueError("附件列表与批次不一致")
    for name, expected in batch["assets"].items():
        check_asset(hub, record, name, expected, public)


def validate_local(directory, batch):
    for name, item in batch["assets"].items():
        path = directory / name
        if (not re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]*", name) or package.is_reparse(path)
                or path.stat().st_size != item["size"] or package.hash_file(path) != item["sha256"]):
            raise ValueError("本地批次内容已被修改")


def advance(hub, directory, batch, confirm=False, *, validate_transition=None):
    """Reconcile the remote release before any write. Never edit public assets."""
    if hub.repo != batch["repo"]:
        raise ValueError("批次目标仓库已改变")
    validate_local(directory, batch)

    def stage(phase, **fields):
        batch.update(phase=phase, **fields)
        save(directory, batch)

    checked = False

    def unchanged(own=None):
        nonlocal checked
        paired = batch.get("protocol") == 2
        read = paired_baseline if paired else baseline
        current, *feeds = read(hub, batch["manifest"], batch["baseline"] is None, own=own)
        if current != batch["baseline"]:
            raise ValueError("发布基线已改变，请基于最新清单重新准备批次")
        # Validate against the actual immutable bytes once per invocation. All
        # later comparisons include both feed digests before either public write.
        if paired and not checked:
            if validate_transition is None:
                raise ValueError("缺少双平台发布校验")
            validate_transition(directory, batch, *feeds)
            checked = True

    if "releaseId" not in batch:
        unchanged()
        # Draft creation may have succeeded even if its response was lost.
        matches = [r for r in hub.releases() if r["tag_name"] == batch["tag"]]
        if matches:
            if (len(matches) != 1 or not matches[0]["draft"] or batch["phase"] != "creating"
                    or matches[0]["target_commitish"] != batch["target"] or matches[0]["body"] != batch["body"]):
                raise ValueError("远端已有同名发布，请检查批次")
            record = matches[0]
        else:
            stage("creating")
            record = hub.create(batch)
        stage("uploading", releaseId=record["id"], link=record["html_url"])
    rid = batch["releaseId"]
    record = hub.get(rid)
    if record["tag_name"] != batch["tag"] or record["prerelease"]:
        raise ValueError("远端发布身份已改变")
    if record["draft"]:
        unchanged()
        present = reconcile_draft(hub, batch, record)
        for name in batch["assets"]:
            if name not in present:
                hub.upload(rid, directory / name)
                present.add(name)
                stage("uploading", uploaded=sorted(present))
        record = hub.get(rid)
        draft_assets(batch, record)
        check_assets(hub, batch, record, False)
        stage("draft")
        if not confirm:
            return "draft"
        if hub.tag_target(batch["tag"]) not in (None, batch["target"]):
            raise ValueError("同名 tag 已指向不同提交，已停止公开")
        unchanged()
        if batch.get("protocol") == 2:
            hub.reserve(batch)
            unchanged()
        stage("publishing")
        hub.change(rid, latest=False)
        record = hub.get(rid)
        if record["draft"]:
            raise ValueError("尚未公开，请重新确认")
    if batch["phase"] not in {"publishing", "public", "switching", "latest"}:
        raise ValueError("草稿已在其他位置公开，请人工核对")
    previous = batch["phase"]
    if previous == "publishing":
        stage("public", link=record["html_url"])
    if hub.commit(batch["tag"]) != batch["target"]:
        raise ValueError("远端 tag 提交与记录不一致")
    check_assets(hub, batch, record, True)
    current = hub.latest()
    if not current or current["id"] != rid:
        if previous == "latest":
            raise ValueError("Latest 已改变，不能回退旧批次")
        unchanged(rid)
        if batch.get("protocol") == 2:
            hub.reserve(batch)
            unchanged(rid)
        stage("switching")
        hub.change(rid, latest=True)
    confirm_latest(hub, batch)
    if MAC_FEEDS.get(batch["manifest"]) in batch["assets"]:
        confirm_latest(hub, batch, peer=True)
    stage("latest", link=record["html_url"])
    return "latest"
