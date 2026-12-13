"""Real version-bound signatures and signed plugin feeds, no GitHub/Apple calls."""
from argparse import Namespace
import json
from unittest import TestCase
from unittest.mock import patch, Mock
import github_releases as github
import release_batch as release
import test_update_delivery as fixtures


class Delivery(TestCase):
    setUp = fixtures.DeliveryTests.setUp
    enter_environment_cleanup = fixtures.DeliveryTests.enter_environment_cleanup
    source = fixtures.DeliveryTests.source
    pack = fixtures.DeliveryTests.pack

    @staticmethod
    def mac_sample(root, directory, version):
        path = directory / f"UiPilot_{version}_aarch64.app.tar.gz"
        path.write_bytes(b"non executable arm64 test data")
        (directory / f"UiPilot_{version}_aarch64.dmg").write_bytes(b"first-install")
        return path

    def prepare(self, version=None, ids=None, platform="windows", *, adhoc=False):
        hub = self.app if version else self.plugins
        args = Namespace(channel="app" if version else "plugins", version=version, plugin=ids,
                         platform=platform, adhoc=adhoc, initialize=not hub.current,
                         notes="change" if version else {pid: pid for pid in ids})
        with patch.object(release, "clean_commit", return_value="b" * 40), \
                patch.object(release, "build_mac", self.mac_sample), \
                patch.object(release, "build_setup", fixtures.DeliveryTests.setup_sample):
            directory = release.prepare(self.root, self.store, hub, args, self.pack)
        batch = github.load(directory)
        self.assertEqual(release.advance(hub, directory, batch), "draft")
        release.verify_batch(directory, batch, hub=hub)
        return directory

    def publish(self, version=None, ids=None, platform="windows"):
        directory = self.prepare(version, ids, platform)
        hub = self.app if version else self.plugins
        self.assertEqual(release.advance(hub, directory, github.load(directory), True), "latest")
        return directory

    def test_adhoc_is_explicit_retained_and_cannot_replace_developer_id(self):
        first = self.publish("0.23.4")
        with patch("macos_release.build_adhoc_update", side_effect=self.mac_sample) as build:
            with self.assertRaisesRegex(ValueError, "仅用于 Mac"):
                self.prepare("0.23.5", adhoc=True)
            path = self.prepare("0.23.5", platform="macos", adhoc=True)
            batch = github.load(path)
            self.assertTrue(batch["adhoc"])
            self.assertIn("未经 Apple 公证", batch["body"])
            self.assertEqual((first / "latest.json").read_bytes(), (path / "latest.json").read_bytes())
            feed = "latest-darwin-aarch64.json"
            self.assertTrue(release.adhoc_feed((path / feed).read_bytes()))
            with self.assertRaisesRegex(ValueError, "签名模式不一致"):
                release.verify_batch(path, dict(batch, adhoc=False))
            self.assertEqual(release.advance(self.app, path, batch, True), "latest")
            win = self.publish("0.23.5")
            self.assertEqual((win / feed).read_bytes(), (path / feed).read_bytes())
            self.publish("0.23.6", platform="macos")
            with self.assertRaisesRegex(ValueError, "禁止切回"):
                self.prepare("0.23.7", platform="macos", adhoc=True)
            build.assert_called_once()

    def test_equal_then_independent_versions_preserve_windows_0234_wire(self):
        win = self.publish("0.23.4")
        mac = self.publish("0.23.4", platform="macos")
        newer = self.publish("0.24.0", platform="macos")
        for other in (mac, newer):
            raw = (other / "latest.json").read_bytes()
            self.assertEqual(raw, (win / "latest.json").read_bytes())
            old = json.loads(raw)
            self.assertEqual(old["version"], "0.23.4")
            self.assertEqual(old["platforms"]["windows-x86_64"]["url"],
                "https://github.com/test/app/releases/download/v0.23.4/UiPilot_tools_0.23.4_x64-setup.exe")
        updated = self.publish("0.23.5")
        name = "latest-darwin-aarch64.json"
        self.assertEqual((updated / name).read_bytes(), (newer / name).read_bytes())
        data = json.loads((updated / name).read_bytes())
        self.assertEqual(data["platforms"]["darwin-aarch64"]["url"],
            "https://github.com/test/app/releases/download/macos-v0.24.0/UiPilot_0.24.0_aarch64.app.tar.gz")
        with self.assertRaises(ValueError):
            self.prepare("0.23.6", platform="macos")
        self.app.current["assets"] = [a for a in self.app.current["assets"] if a["name"] != name]
        with self.assertRaises(ValueError):
            self.prepare("0.23.6")

    def test_before_any_mac_feed_latest_still_has_to_match_the_windows_release(self):
        self.publish("0.23.4")
        self.app.current["tag_name"] = "v0.23.3"
        with self.assertRaisesRegex(ValueError, "Latest"):
            self.prepare("0.23.5")
        self.publish(ids=list(release.OFFICIAL))
        self.plugins.current["tag_name"] = "plugins-20261213-92"
        self.source(self.notes, "1.1.0", "1.0.0")
        with self.assertRaisesRegex(ValueError, "Latest"):
            self.prepare(ids=[self.notes])

    def test_retained_app_tamper_and_competing_drafts(self):
        self.publish("0.23.4")
        a = self.prepare("0.23.5", platform="macos")
        b = self.prepare("0.23.5")
        old = next(item for item in self.app.current["assets"] if item["name"].endswith(".exe"))
        with patch.dict(old, data=b"tampered"), self.assertRaises(ValueError):
            release.verify_batch(a, github.load(a), hub=self.app)
        release.advance(self.app, a, github.load(a), True)
        with self.assertRaises(ValueError):
            release.advance(self.app, b, github.load(b), True)
        self.assertTrue(self.app.get(github.load(b)["releaseId"])["draft"])

    def test_retargeted_signed_plugin_draft_cannot_revert_a_competing_entry(self):
        self.publish(ids=list(release.OFFICIAL))
        other = next(pid for pid in release.OFFICIAL if pid != self.notes)
        for pid in (self.notes, other):
            self.source(pid, "1.1.0", "1.0.0")
        stale = self.prepare(ids=[other])
        self.publish(ids=[self.notes])
        batch = github.load(stale)
        batch["baseline"] = github.paired_baseline(self.plugins, "plugins.json", False)[0]
        release.verify_batch(stale, batch, hub=self.plugins)
        for confirm in (False, True):
            with self.subTest(confirm=confirm), self.assertRaises(ValueError):
                release.advance(self.plugins, stale, batch, confirm)
        self.assertTrue(self.plugins.get(batch["releaseId"])["draft"])
        self.assertEqual(self.plugins.owner, self.plugins.current["id"])

    def test_retargeted_signed_app_draft_cannot_downgrade_latest(self):
        self.publish("0.23.4")
        stale = self.prepare("0.23.5")
        self.publish("0.23.6")
        batch = github.load(stale)
        batch["baseline"] = github.paired_baseline(self.app, "latest.json", False)[0]
        release.verify_batch(stale, batch, hub=self.app)
        with self.assertRaises(ValueError):
            release.advance(self.app, stale, batch, True)
        self.assertTrue(self.app.get(batch["releaseId"])["draft"])
        self.assertEqual(self.app.owner, self.app.current["id"])
        with self.assertRaisesRegex(ValueError, "更高版本"):
            self.prepare("0.23.5")
        self.publish("0.23.7")

    def test_separate_builds_same_id_then_universal_partial_and_windows_only(self):
        win = self.publish(ids=list(release.OFFICIAL))
        mac = self.publish(ids=[self.notes], platform="macos")
        self.assertEqual((mac / "plugins.json").read_bytes(), (win / "plugins.json").read_bytes())
        def entries(folder, platform):
            name = "plugins-macos.json" if platform == "macos" else "plugins.json"
            raw = (folder / name).read_bytes()
            return json.loads(release.catalog(self.plugins.repo, raw, platform=platform))["plugins"]
        w = entries(mac, "windows")
        m = entries(mac, "macos")
        self.assertEqual(w[1:], m[1:])
        self.assertNotEqual(w[0]["url"], m[0]["url"])
        self.source(self.notes, "1.0.1", "1.0.0")
        both = self.publish(ids=[self.notes], platform="all")
        self.assertEqual(entries(both, "windows"), entries(both, "macos"))
        self.source(self.notes, "1.0.2", "1.0.0")
        self.publish(ids=[self.notes])
        self.assertEqual(entries(both, "macos"), entries(self.store / self.plugins.current["tag_name"], "macos"))


class Reservation(TestCase):
    def test_reject_bad_tokens_before_building_request_without_echo(self):
        for token in ("secret\r\nTest", "secret value", "secret\x00", "secret\t", "secret秘密"):
            with self.subTest():
                with self.assertRaises(ValueError) as error:
                    github.GitHub("test/repo", token)
                self.assertNotIn("secret", str(error.exception))


    def test_competing_claims_and_lost_fast_forward_response(self):
        hub = github.GitHub("test/repo", "fake")
        commits = {"a"*40: {"tree": {"sha":"b"*40}}}
        ledger = {}
        def request(path, method="GET", body=None, **kwargs):
            if path.startswith("/git/commits/"):
                return commits[path.split("/")[-1]]
            if path == "/git/commits":
                sha = str(len(commits))*40
                commits[sha] = {**body, "tree":{"sha":body["tree"]}}
                return {"sha":sha}
            if method == "GET":
                return ledger.get("ref")
            if method == "POST":
                self.assertEqual(body["ref"], "refs/heads/uipilot-release-ledger")
            else:
                self.assertIs(body["force"], False)
                self.assertEqual(commits[body["sha"]]["parents"], [ledger["ref"]["object"]["sha"]])
            ledger["ref"] = {"ref":"refs/heads/uipilot-release-ledger", "object":{"type":"commit","sha":body["sha"]}}
            raise OSError("lost")
        hub.request = Mock(side_effect=request)
        batch = dict(target="a"*40, releaseId=50, tag="x", assets={}, baseline={"id":49})
        for base in (49, 50):
            batch.update(baseline={"id":base}, releaseId=base+1)
            with self.assertRaises(OSError):
                hub.reserve(batch)
            hub.reserve(batch)
            with self.assertRaises(ValueError):
                hub.reserve(dict(batch, releaseId=base+2))
