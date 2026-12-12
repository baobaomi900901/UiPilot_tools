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
        self.promotions = self.publications = 0
        self.break_upload = False
        self.corrupt = False
        self.lost = False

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
        self.records[rid]["assets"].append({"name": path.name, "data": path.read_bytes()})

    def read(self, record, name, size, *, public=False, latest=False):
        if latest:
            record = self.current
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
