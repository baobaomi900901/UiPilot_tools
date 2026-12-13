import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch
from urllib.error import HTTPError, URLError
from http.client import IncompleteRead
from urllib.request import Request

from github_releases import (GitHub, SafeRedirect, baseline, advance, save, load)


class LocalHub:
    def __init__(self, repo="example/app"):
        self.repo = repo
        self.current = None
        self.records = {}
        self.uploads = []
        self.deleted = []
        self.promotions = self.publications = 0
        self.break_upload = False
        self.corrupt = False
        self.lost = False

    def reserve(self, batch):
        current = getattr(self, "owner", None)
        if current not in (None, batch["releaseId"], (batch["baseline"] or {}).get("id")):
            raise ValueError("基线已占用")
        self.owner = batch["releaseId"]

    def latest(self):
        return self.current

    def releases(self):
        return list(self.records.values())

    def create(self, batch):
        rec = {"id": len(self.records) + 1, "tag_name": batch["tag"], "draft": True,
               "body": batch["body"], "target_commitish": batch["target"], "prerelease": False,
               "html_url": "https://github.com/example/app/releases", "assets": []}
        self.records[rec["id"]] = rec
        return rec

    def get(self, rid):
        return self.records[rid]

    def commit(self, ref):
        return "a" * 40

    def tag_target(self, tag):
        return None

    def upload(self, rid, path):
        if self.break_upload and self.uploads:
            raise OSError("network")
        self.uploads.append(path.name)
        self.records[rid]["assets"].append({"name": path.name, "data": path.read_bytes(),
                                             "id": len(self.uploads), "state": "uploaded",
                                             "size": path.stat().st_size})

    def delete_asset(self, asset_id):
        self.deleted.append(asset_id)
        for record in self.records.values():
            record["assets"] = [a for a in record["assets"] if a["id"] != asset_id]

    def read(self, record, name, size, *, public=False, latest=False):
        if latest:
            record = self.current
        elif public:
            record = next(r for r in self.releases() if r["tag_name"] == record["tag_name"])
        if public and self.corrupt:
            return b"tampered"
        return next(a["data"] for a in record["assets"] if a["name"] == name)

    def change(self, rid, *, latest):
        if latest:
            self.promotions += 1
            self.current = self.records[rid]
            if self.lost:
                raise OSError("lost")
        else:
            self.publications += 1
            self.records[rid]["draft"] = False


class GithubTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.hub = LocalHub()
        self.batch = {"repo": self.hub.repo, "baseline": None, "tag": "v1.2.3", "body": "notes",
                      "target": "a"*40, "manifest": "latest.json", "assets": {}, "phase": "built"}
        for name in ("app.exe", "latest.json"):
            data = name.encode()
            (self.directory / name).write_bytes(data)
            self.batch["assets"][name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        save(self.directory, self.batch)

    def run_batch(self, confirm=False):
        return advance(self.hub, self.directory, load(self.directory), confirm)

    def test_empty_requires_explicit_initialization_and_no_history(self):
        with self.assertRaises(ValueError):
            baseline(self.hub, "latest.json", False)
        self.assertEqual(baseline(self.hub, "latest.json", True), (None, None))
        self.hub.create(self.batch)["draft"] = False
        with self.assertRaises(ValueError):
            baseline(self.hub, "latest.json", True)
        self.hub.latest = Mock(side_effect=OSError())
        with self.assertRaises(OSError):
            baseline(self.hub, "latest.json", True)

    def test_resume_draft_only_missing_then_wait_for_confirm(self):
        self.hub.break_upload = True
        with self.assertRaises(OSError):
            self.run_batch()
        self.hub.break_upload = False
        self.assertEqual(self.run_batch(), "draft")
        self.assertEqual(self.hub.uploads, ["app.exe", "latest.json"])
        self.assertEqual(self.hub.publications, 0)
        self.assertEqual(self.run_batch(True), "latest")

    def test_drift_before_publishing_and_before_switch(self):
        self.run_batch()
        competitor = self.hub.create(dict(self.batch, tag="v1.2.4"))
        competitor["draft"] = False
        competitor["assets"] = self.hub.get(1)["assets"]
        self.hub.current = competitor
        with self.assertRaises(ValueError):
            self.run_batch(True)
        self.assertEqual(self.hub.publications, 0)
        self.hub.current = None
        competitor["draft"] = True
        original = self.hub.change
        def race(rid, *, latest):
            original(rid, latest=latest)
            self.hub.current = competitor
            competitor["draft"] = False
        self.hub.change = race
        with self.assertRaises(ValueError):
            self.run_batch(True)
        self.assertEqual(self.hub.promotions, 0)

    def test_public_read_failure_never_promotes_and_lost_reply_reconciles(self):
        self.run_batch()
        self.hub.corrupt = True
        with self.assertRaises(ValueError):
            self.run_batch(True)
        self.assertEqual(load(self.directory)["phase"], "public")
        self.assertEqual(self.hub.promotions, 0)
        self.hub.corrupt = False
        self.hub.lost = True
        with self.assertRaises(OSError):
            self.run_batch()
        self.assertEqual(self.run_batch(), "latest")
        self.assertEqual(self.run_batch(), "latest")
        self.assertEqual((self.hub.publications, self.hub.promotions), (1, 1))

    def test_changed_remote_asset_not_replaced(self):
        self.run_batch()
        self.hub.get(1)["assets"][0]["data"] = b"different"
        with self.assertRaises(ValueError):
            self.run_batch(True)
        self.assertEqual(self.hub.publications, 0)

    def old_latest(self):
        prior = self.hub.create(dict(self.batch, tag="v1.2.2"))
        prior.update(draft=False, assets=[{"name": "latest.json", "data": b"previous"}])
        self.hub.current = prior
        self.batch["baseline"], _ = baseline(self.hub, "latest.json", False)
        save(self.directory, self.batch)
        self.run_batch()
        original = self.hub.read
        def delayed(record, name, size, *, public=False, latest=False):
            if latest and self.hub.promotions:
                return self.cached()
            return original(record, name, size, public=public, latest=latest)
        self.hub.read = delayed
        self.cached = Mock(return_value=b"previous")
        return prior

    @patch("github_releases.time.sleep")
    def test_old_cdn_manifest_retries_reads_without_republishing(self, sleep):
        self.old_latest()
        self.cached.side_effect = [b"previous", b"previous", b"latest.json"]
        self.assertEqual(self.run_batch(True), "latest")
        delays = [call.args[0] for call in sleep.call_args_list]
        self.assertEqual(len(delays), 2)
        self.assertGreater(delays[1], delays[0])
        self.assertEqual((self.hub.publications, self.hub.promotions), (1, 1))

    @patch("github_releases.time.sleep")
    def test_cdn_timeout_and_recovery_never_repeat_switch(self, sleep):
        self.old_latest()
        with self.assertRaisesRegex(ValueError, "resume"):
            self.run_batch(True)
        self.assertEqual(load(self.directory)["phase"], "switching")
        total = sum(call.args[0] for call in sleep.call_args_list)
        self.assertTrue(180 <= total <= 240)
        self.cached.return_value = b"latest.json"
        self.assertEqual(self.run_batch(), "latest")
        self.assertEqual((self.hub.publications, self.hub.promotions), (1, 1))

    @patch("github_releases.time.sleep")
    def test_latest_unknown_bytes_or_api_drift_stop_immediately(self, sleep):
        prior = self.old_latest()
        self.cached.return_value = b"not a known manifest"
        with self.assertRaises(ValueError):
            self.run_batch(True)
        sleep.assert_not_called()
        self.cached.return_value = b"previous"
        sleep.side_effect = lambda _: setattr(self.hub, "current", prior)
        with self.assertRaises(ValueError):
            self.run_batch()
        self.assertEqual(sleep.call_count, 1)
        self.assertEqual(self.hub.promotions, 1)

    def interrupt_upload(self):
        self.hub.break_upload = True
        with self.assertRaises(OSError):
            self.run_batch()
        self.hub.break_upload = False
        starter = {"name": "latest.json", "id": 45, "size": 0, "data": b"", "state": "starter"}
        self.hub.get(1)["assets"].append(starter)
        return starter

    def test_retry_only_the_empty_unacknowledged_draft_starter(self):
        self.interrupt_upload()
        self.assertEqual(self.run_batch(), "draft")
        self.assertEqual(self.hub.deleted, [45])
        self.assertEqual(self.hub.uploads, ["app.exe", "latest.json"])
        self.assertEqual(self.hub.publications, 0)
        self.assertEqual(self.run_batch(), "draft")
        self.assertEqual(self.hub.deleted, [45])

    def test_reject_inconsistent_assets_or_changed_draft_before_delete(self):
        starter = self.interrupt_upload()
        original = starter.copy()
        for delta in ({"size": 1}, {"state": "uploaded"}, {"state": "unknown"}, {"id": 1},
                      {"id": None}, {"size": None}, {"name": "foreign"}):
            starter.update({**original, **delta})
            with self.subTest(delta=delta), self.assertRaises(ValueError):
                self.run_batch()
        starter.update(original)
        record = self.hub.get(1)
        for change in ({"target_commitish": "bad"}, {"tag_name": "bad"}, {"body": "bad"},
                       {"draft": False}, {"id": 23}):
            with self.subTest(change=change), patch.dict(record, change), self.assertRaises(ValueError):
                self.run_batch()
        self.assertEqual(self.hub.deleted, [])
        self.assertEqual(self.hub.uploads, ["app.exe"])

    def test_draft_or_asset_changed_immediately_before_delete(self):
        self.interrupt_upload()
        current = self.hub.get(1)
        for changed in [dict(current, draft=False), dict(current, assets=[
                current["assets"][0], dict(current["assets"][1], state="uploaded")])]:
            self.hub.get = Mock(side_effect=[current, changed])
            with self.assertRaises(ValueError):
                self.run_batch()
        self.assertEqual(self.hub.deleted, [])
        self.assertEqual(self.hub.uploads, ["app.exe"])

    def test_starter_with_missing_or_tampered_acknowledged_asset_is_not_deleted(self):
        starter = self.interrupt_upload()
        record = self.hub.get(1)
        acknowledged = record["assets"][0]
        for others in [[], [dict(acknowledged, data=b"invalid")]]:
            record["assets"] = [*others, starter]
            with self.assertRaises(ValueError):
                self.run_batch()
        self.assertEqual(self.hub.deleted, [])
        self.assertEqual(self.hub.uploads, ["app.exe"])

    def test_lost_starter_delete_response_resume_reconciles_before_upload(self):
        self.interrupt_upload()
        delete = self.hub.delete_asset
        def missing_reply(asset_id):
            delete(asset_id)
            raise OSError("lost")
        self.hub.delete_asset = missing_reply
        with self.assertRaises(OSError):
            self.run_batch()
        self.assertEqual(self.hub.uploads, ["app.exe"])
        self.assertEqual(self.run_batch(), "draft")
        self.assertEqual(self.hub.deleted, [45])
        self.assertEqual(self.hub.uploads, ["app.exe", "latest.json"])

    def test_delete_asset_204_and_lost_reply_never_repeats_write(self):
        hub = GitHub("example/app", "test")
        hub.opener = MagicMock()
        response = hub.opener.open.return_value.__enter__.return_value
        response.status = 204
        response.read.return_value = b""
        hub.delete_asset(45)
        req = hub.opener.open.call_args.args[0]
        self.assertEqual(req.get_method(), "DELETE")
        self.assertEqual(req.full_url, "https://api.github.com/repos/example/app/releases/assets/45")
        hub.opener.open.side_effect = TimeoutError()
        with self.assertRaises(OSError):
            hub.delete_asset(45)
        self.assertEqual(hub.opener.open.call_count, 2)

    def test_conflicting_tag_created_during_review_blocks_publication(self):
        self.run_batch()
        self.hub.tag_target = Mock(return_value="b" * 40)
        with self.assertRaises(ValueError):
            self.run_batch(True)
        self.assertEqual(self.hub.publications, 0)

    def test_first_release_visible_immediately_does_not_need_second_switch(self):
        self.run_batch()
        change = self.hub.change
        def first(rid, *, latest):
            change(rid, latest=latest)
            self.hub.current = self.hub.get(rid)
            self.hub.current["html_url"] = "https://github.com/example/app/releases/tag/v1.2.3"
        self.hub.change = first
        self.assertEqual(self.run_batch(True), "latest")
        self.assertEqual(load(self.directory)["link"], self.hub.current["html_url"])
        self.assertEqual(self.hub.promotions, 0)

    @patch("github_releases.time.sleep")
    def test_only_transient_reads_retry_with_a_limit(self, sleep):
        hub = GitHub("example/app", "test")
        hub.opener = MagicMock()
        response = MagicMock()
        response.__enter__.return_value.read.return_value = b"ok"
        hub.opener.open.side_effect = [URLError("offline"), IncompleteRead(b"x"), response]
        self.assertEqual(hub.read({}, "latest.json", 10, public=True, latest=True), b"ok")
        self.assertEqual(sleep.call_count, 2)
        for call in hub.opener.open.call_args_list:
            self.assertIsNone(call.args[0].get_header("Authorization"))
        hub.opener.open.reset_mock()
        hub.opener.open.side_effect = TimeoutError()
        with self.assertRaisesRegex(OSError, "3 次"):
            hub.latest()
        self.assertEqual(hub.opener.open.call_count, 3)
        hub.opener.open.reset_mock()
        with self.assertRaisesRegex(OSError, "resume"):
            hub.change(1, latest=False)
        self.assertEqual(hub.opener.open.call_count, 1)
        hub.opener.open.reset_mock()
        hub.opener.open.side_effect = HTTPError("https://github.com", 404, "", {}, None)
        self.assertIsNone(hub.latest())
        self.assertEqual(hub.opener.open.call_count, 1)

    def test_private_archived_or_moved_release_repository_is_rejected(self):
        hub = GitHub("example/app", "unused")
        record = dict(private=False, visibility="public", archived=False, full_name="Example/App")
        hub.request = Mock(return_value=record)
        hub.require_public_repo()
        for change in [dict(private=True), dict(visibility="internal"), dict(archived=True),
                       dict(full_name="different/app")]:
            hub.request.return_value = {**record, **change}
            with self.assertRaises(ValueError):
                hub.require_public_repo()

    def test_initial_public_request_keeps_latest_and_anonymous_read_has_no_token(self):
        hub = GitHub("example/app", "secret")
        hub.opener = MagicMock()
        hub.opener.open.return_value.__enter__.return_value.read.return_value = b"{}"
        hub.change(7, latest=False)
        req = hub.opener.open.call_args.args[0]
        self.assertEqual(req.get_method(), "PATCH")
        self.assertIn(b'"make_latest": "false"', req.data)
        self.assertEqual(req.get_header("Authorization"), "Bearer secret")
        hub.read({"tag_name": "v1.0.0"}, "latest.json", 10, public=True, latest=True)
        req = hub.opener.open.call_args.args[0]
        self.assertEqual(req.full_url, "https://github.com/example/app/releases/latest/download/latest.json")
        self.assertIsNone(req.get_header("Authorization"))

    def test_credential_scope_and_redirects(self):
        req = Request("https://api.github.com/x", headers={"Authorization": "Bearer secret"})
        follow = SafeRedirect().redirect_request(req, None, 302, "", {}, "https://release-assets.githubusercontent.com/x")
        self.assertIsNone(follow.get_header("Authorization"))
        for bad in ("https://example.org/x", "http://github.com/x"):
            with self.assertRaises(ValueError):
                SafeRedirect().redirect_request(req, None, 302, "", {}, bad)
        with self.assertRaises(ValueError):
            GitHub("example/app/../../other", "secret")
