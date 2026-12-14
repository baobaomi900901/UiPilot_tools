"""Local-only workflow and release simulations. No network or production keys."""
import argparse
import hashlib
import io
import json
import os
import subprocess
import unittest
from unittest.mock import patch
import zipfile

import github_releases as github
import paired_release
import release_batch as release
import test_cross_platform_release as fixtures
import windows_cloud as cloud


SHA = "b" * 40
VERSION = "0.23.5"
EXE = b"MZ non-executable test data"
NAME = release.app_details("windows", VERSION)[2]


def archive(inputs, change=None, *, extra=False):
    output = io.BytesIO()
    report = dict(cloud.evidence(inputs, 20), size=len(EXE), sha256=hashlib.sha256(EXE).hexdigest())
    report.update(change or {})
    with zipfile.ZipFile(output, "w") as zipped:
        zipped.writestr(NAME, EXE)
        zipped.writestr("receipt.json", json.dumps(report))
        if extra:
            zipped.writestr("../extra", "no")
    return output.getvalue()


class Actions:
    def __init__(self):
        self.calls = []
        self.ranges = []
        self.run = {}
        self.asset = {}

    def __call__(self, path, body=None, byte_range=None):
        self.calls.append(path)
        if path == "commits/main":
            return {"sha": SHA}
        if path == "actions/workflows/windows-setup.yml/dispatches":
            assert body["ref"] == "main"
            self.inputs = body["inputs"]
            self.data = archive(self.inputs)
            return {"workflow_run_id": 20}
        if path.startswith("actions/workflows/windows-setup.yml/runs?"):
            return {"workflow_runs":[self("actions/runs/20")]}
        if path == "actions/runs/20":
            owner = {"full_name": cloud.REPO}
            expected = dict(id=20, event="workflow_dispatch", head_sha=SHA, path=cloud.WORKFLOW,
                            head_branch="main", run_attempt=1, repository=owner, head_repository=owner,
                            display_title=f"Setup {VERSION} · {self.inputs['request_id']}",
                            status="completed", conclusion="success")
            return dict(expected, **self.run)
        if path == "actions/runs/20/artifacts":
            item = dict(id=30, name="windows-setup-20", expired=False, size_in_bytes=len(self.data),
                        digest="sha256:" + hashlib.sha256(self.data).hexdigest())
            return {"total_count": 1, "artifacts": [dict(item, **self.asset)]}
        if path == "actions/artifacts/30/zip" and byte_range is not None:
            self.ranges.append(byte_range)
            start, end = byte_range
            return self.data[start:end+1]
        raise AssertionError(path)


class CloudTests(unittest.TestCase):
    def setUp(self):
        self.delivery = fixtures.Delivery()
        self.addCleanup(self.delivery.doCleanups)
        self.delivery.setUp()
        self.root, self.hub, self.store = self.delivery.root, self.delivery.app, self.delivery.store
        self.delivery.publish("0.23.4")
        self.actions = Actions()
        self.config = {"UIPILOT_APP_RELEASE_REPO": self.hub.repo,
                       "UIPILOT_PLUGIN_RELEASE_REPO": self.delivery.plugins.repo, "GH_TOKEN": "test-only"}
        for mock in [patch.dict(os.environ, self.config), patch.object(cloud, "api", self.actions),
                     patch.object(release, "clean_commit", return_value=SHA)]:
            mock.start()
            self.addCleanup(mock.stop)
        self.request = argparse.Namespace(version=VERSION, confirm=True, prompt_password=False,
                                          notes={"windows": "Windows changes", "macos": "Mac changes"})

    def test_gh_subprocess_has_no_release_credentials(self):
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b'{}')) as run:
            real_api("commits/main")
        env = run.call_args.kwargs["env"]
        self.assertFalse(set(env) & cloud.package.RELEASE_SECRETS)

    @patch("sys.platform", "darwin")
    @patch("platform.machine", return_value="arm64")
    def test_download_only_and_payload_allowlist(self, machine):
        self.assertEqual(release.dispatch(["cloud-setup", "--version", VERSION], self.root, None, None), 0)
        self.assertEqual((self.root / "artifacts/packages/setup" / NAME).read_bytes(), EXE)
        self.assertEqual(len(self.hub.records), 1)
        self.assertEqual(set(self.actions.inputs), {"version", "source", "request_id", "app_repo",
                                                   "plugin_repo", "app_public", "plugin_public"})

        with self.assertRaisesRegex(ValueError, "同名"):
            release.dispatch(["cloud-setup", "--version", VERSION], self.root, None, None)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)

    def test_no_dispatch_for_other_main(self):
        with patch.object(cloud, "api", return_value={"sha": "f" * 40}) as api:
            with self.assertRaisesRegex(ValueError, "同步"):
                cloud.build(self.root, self.store, VERSION)
            api.assert_called_once_with("commits/main")

    def test_pending_run_metadata_must_converge_before_download(self):
        inputs = cloud.request_fields(VERSION, SHA, "a"*32)
        self.actions("actions/workflows/windows-setup.yml/dispatches",
                     body={"ref": "main", "inputs": inputs})
        ready = self.actions("actions/runs/20")
        pending = dict(ready, display_title="UiPilot Windows Setup", status="queued", conclusion=None)
        with patch.object(cloud.time, "sleep"), patch.object(cloud, "api", side_effect=[pending, ready]) as api:
            cloud.wait_for_run(20, inputs)
            self.assertEqual(api.call_count, 2)
        with patch.object(cloud.time, "sleep"), patch.object(cloud, "api", return_value=pending) as api:
            with self.assertRaisesRegex(ValueError, "display_title"):
                cloud.wait_for_run(20, inputs)
            self.assertEqual(api.call_count, 4)
        with patch.object(cloud, "api", return_value=dict(pending, head_sha="f"*40)) as api:
            with self.assertRaisesRegex(ValueError, "head_sha"):
                cloud.wait_for_run(20, inputs)
            api.assert_called_once()

    def test_run_and_digest_must_match(self):
        for change in (dict(id=100), dict(event="push"), dict(head_sha="f"*40), dict(head_branch="fork"),
                       dict(path="other.yml"), dict(run_attempt=2), dict(conclusion="failure"),
                       dict(head_repository={"full_name": "other/repo"}), dict(display_title="old")):
            self.actions.run = change
            with self.subTest(change=change), self.assertRaises(ValueError):
                cloud.build(self.root, self.store, VERSION)
        self.actions.run = {}
        for change in (dict(digest="sha256:bad"), dict(expired=True), dict(size_in_bytes=0), dict(name="old")):
            self.actions.asset = change
            with self.subTest(change=change), self.assertRaises(ValueError):
                cloud.build(self.root, self.store, VERSION)
        self.assertFalse((self.store / NAME).exists())

    def test_archive_and_receipt_are_bound(self):
        inputs = cloud.request_fields(VERSION, SHA, "f"*32)
        for change in (dict(inputsSha256="bad"), dict(size=1), dict(sha256="bad"), dict(source="bad"),
                       dict(run=4), dict(request="old"), dict(version="9.9.9"), {}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                cloud.extract(archive(inputs, change, extra=not change), self.store, inputs, 20)
        self.assertFalse((self.store / NAME).exists())
        self.assertFalse((self.root / "extra").exists())

    def test_interrupted_download_restores_original_run_and_only_missing_ranges(self):
        def broken(path, **kw):
            if kw.get("byte_range", (None,))[0] == 128:
                raise OSError("connection lost")
            return self.actions(path, **kw)

        with patch.object(cloud, "api", side_effect=broken), patch("windows_download.BACKOFF", (0,)), \
                patch("windows_download.CHUNK", 128), patch("windows_download.WORKERS", 1):
            with self.assertRaises(OSError):
                cloud.build(self.root, self.store, VERSION)
        self.assertFalse((self.store / NAME).exists())
        self.assertIn((0, 127), self.actions.ranges)
        with patch("windows_download.CHUNK", 128):
            setup = cloud.build(self.root, self.store, VERSION)
        self.assertEqual(setup.read_bytes(), EXE)
        self.assertEqual(self.actions.ranges.count((0, 127)), 1)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)
        self.assertEqual(self.actions.calls.count("actions/runs/20"), 2)

    def test_lost_dispatch_response_recovers_by_nonce_without_second_post(self):
        def lost(path, **kw):
            response = self.actions(path, **kw)
            if kw.get("body"):
                raise OSError("lost dispatch response")
            return response
        with patch.object(cloud, "api", side_effect=lost), self.assertRaises(OSError):
            cloud.build(self.root, self.store, VERSION)
        self.assertEqual(cloud.build(self.root, self.store, VERSION).read_bytes(), EXE)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)

    def test_cached_zip_never_skips_validation_or_crosses_configurations(self):
        setup = cloud.build(self.root, self.store, VERSION)
        setup.unlink()
        self.actions.run["head_sha"] = "d"*40
        with self.assertRaisesRegex(ValueError, "head_sha"):
            cloud.build(self.root, self.store, VERSION)
        self.actions.run.clear()
        self.actions.asset["expired"] = True
        with self.assertRaisesRegex(ValueError, "过期"):
            cloud.build(self.root, self.store, VERSION)
        self.actions.asset.clear()
        cloud.build(self.root, self.store, VERSION).unlink()
        with patch.dict(os.environ, UIPILOT_PLUGIN_RELEASE_REPO="example/new"):
            cloud.build(self.root, self.store, VERSION)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 3)

    def test_range_request_uses_gh_login_and_never_exports_release_token(self):
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"abc")) as run:
            self.assertEqual(real_api("actions/artifacts/42/zip", byte_range=(2, 4)), b"abc")
        self.assertIn("Range: bytes=2-4", run.call_args.args[0])
        self.assertFalse(set(run.call_args.kwargs["env"]) & cloud.package.RELEASE_SECRETS)

    def test_transient_range_errors_and_short_reads_are_retried_without_another_build(self):
        attempts = []
        def unstable(path, **kw):
            if "byte_range" in kw:
                attempts.append(kw["byte_range"])
                if len(attempts) == 1:
                    raise OSError("network error")
                if len(attempts) == 2:
                    return b"short"
            return self.actions(path, **kw)
        with patch.object(cloud, "api", side_effect=unstable), patch("windows_download.BACKOFF", (0, 0)):
            self.assertEqual(cloud.build(self.root, self.store, VERSION).read_bytes(), EXE)
        self.assertEqual(len(attempts), 3)
        self.assertEqual(len(set(attempts)), 1)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)

    def test_cached_bytes_with_wrong_digest_never_reach_signing(self):
        setup = cloud.build(self.root, self.store, VERSION)
        setup.unlink()
        cached = next((self.root / "artifacts/packages/.windows-cloud").rglob("*.part"))
        cached.write_bytes(b"x" * cached.stat().st_size)
        with self.assertRaisesRegex(ValueError, "摘要不匹配"):
            cloud.build(self.root, self.store, VERSION)
        self.assertFalse(cached.exists())
        self.assertFalse(setup.exists())
        self.assertEqual(cloud.build(self.root, self.store, VERSION).read_bytes(), EXE)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)

    def test_lost_dispatch_never_adopts_an_unrelated_run(self):
        def unknown(path, **kw):
            if kw.get("body"):
                raise OSError("POST timed out")
            if path.startswith("actions/workflows/windows-setup.yml/runs?"):
                return {"workflow_runs": [{"id": 22, "display_title": "Setup 0.23.5 · other"}]}
            return self.actions(path, **kw)
        with patch.object(cloud, "api", side_effect=unknown):
            with self.assertRaises(OSError):
                cloud.build(self.root, self.store, VERSION)
            with self.assertRaisesRegex(ValueError, "无法唯一定位"):
                cloud.build(self.root, self.store, VERSION)
        self.assertFalse((self.store / NAME).exists())

    def test_wait_interruption_resumes_same_run_and_prints_progress(self):
        def waiting(path, **kw):
            result = self.actions(path, **kw)
            if path == "actions/runs/20":
                result.update(status="in_progress", conclusion=None)
            return result
        with patch.object(cloud, "api", side_effect=waiting), \
                patch.object(cloud.time, "sleep", side_effect=KeyboardInterrupt), \
                patch("builtins.print") as emit, self.assertRaises(KeyboardInterrupt):
            cloud.build(self.root, self.store, VERSION)
        self.assertIn("云端构建中", str(emit.call_args_list))
        self.assertIn("重新选择原菜单", str(emit.call_args_list))
        self.assertEqual(cloud.build(self.root, self.store, VERSION).read_bytes(), EXE)
        self.assertEqual(self.actions.calls.count("actions/workflows/windows-setup.yml/dispatches"), 1)

    def test_windows_draft_signed_locally(self):
        notes = self.root / "notes"
        notes.write_text("Windows")
        args = release.arguments(["prepare", "app", "--windows-cloud", "--version", VERSION,
                                  "--notes-file", str(notes)])
        args.platform = "windows"
        with patch.object(release, "build_setup", side_effect=AssertionError("no native build on Mac")):
            directory = release.prepare(self.root, self.store, self.hub, args, None)
        batch = github.load(directory)
        self.assertEqual(release.advance(self.hub, directory, batch), "draft")
        self.assertEqual(self.hub.current["tag_name"], "v0.23.4")
        self.assertTrue((directory / (NAME + ".sig")).is_file())
        (directory / NAME).write_bytes(b"MZ changed")
        with self.assertRaises(ValueError):
            release.verify_batch(directory, batch, hub=self.hub)

    def pair(self):
        with patch("macos_release.build_adhoc_update", self.delivery.mac_sample):
            return paired_release.publish(self.root, self.store, self.hub, self.request)

    def test_windows_job_validates_host_and_embedded_config(self):
        env = dict(GITHUB_REPOSITORY=cloud.REPO, GITHUB_REF="refs/heads/main", GITHUB_RUN_ATTEMPT="1",
                   GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_SHA=SHA, GITHUB_RUN_ID="20",
                   SETUP_VERSION=VERSION, SETUP_REQUEST="e"*32, UIPILOT_SCREENSHOT_COMPONENT_MODE="reuse")
        inputs = cloud.request_fields(VERSION, SHA, "e"*32)
        host = self.root / "src-tauri/target/release/host.exe"
        host.parent.mkdir(parents=True)
        cloud.package.write_json(self.root / "src-tauri/tauri.conf.json", {"mainBinaryName": "host"})
        host.write_bytes(b" ".join(inputs[k].encode() for k in ("app_repo", "plugin_repo", "app_public", "plugin_public")))

        def setup(root, out, version):
            self.assertFalse(set(os.environ) & cloud.package.RELEASE_SECRETS)
            (out / NAME).write_bytes(EXE)
            return out / NAME

        with patch.dict(os.environ, env), patch("sys.platform", "win32"), patch.object(cloud.package, "ROOT", self.root), \
                patch.object(release, "build_setup", setup), patch.object(cloud.provider_build, "validate_pe_x64") as verify:
            cloud.runner()
            verify.assert_called_once_with(host)
            receipt = cloud.package.read_json(self.root / "artifacts/packages/cloud-output/receipt.json")
            self.assertEqual(receipt, dict(cloud.evidence(inputs, 20), size=len(EXE), sha256=hashlib.sha256(EXE).hexdigest()))

    def test_cli_builds_both_using_an_existing_adhoc_baseline(self):
        with patch("macos_release.build_adhoc_update", self.delivery.mac_sample):
            old = self.delivery.prepare("0.23.4", platform="macos", adhoc=True)
            release.advance(self.hub, old, github.load(old), True)
            notes = self.root / "notes.md"
            notes.write_text("release")
            with patch("sys.platform", "darwin"), patch("platform.machine", return_value="arm64"), \
                    patch.object(github, "GitHub", return_value=self.hub), \
                    patch.object(self.hub, "require_public_repo", create=True):
                release.dispatch(["publish-both", "--version", VERSION, "--windows-notes", str(notes),
                                  "--macos-notes", str(notes), "--confirm"], self.root, None, None)
        self.assertEqual(self.hub.current["tag_name"], "macos-v" + VERSION)
        win = self.root / "artifacts/packages/.releases" / ("app-" + VERSION)
        self.assertEqual((old / "latest-darwin-aarch64.json").read_bytes(),
                         (win / "latest-darwin-aarch64.json").read_bytes())

    def test_adhoc_cannot_replace_developer_id(self):
        self.delivery.publish("0.23.4", platform="macos")
        # A previous developer-id feed must never be replaced with ad-hoc.
        with self.assertRaisesRegex(ValueError, "禁止切回"):
            self.pair()
        self.assertEqual(len(self.hub.records), 2)
        self.assertFalse(self.actions.calls)

    def test_pair_publishes_serially_with_matching_feeds(self):
        self.assertEqual(self.pair(), 0)
        self.assertEqual(self.hub.current["tag_name"], "macos-v" + VERSION)
        win, mac = self.store / ("app-" + VERSION), self.store / ("app-macos-" + VERSION)
        self.assertEqual((win / "latest.json").read_bytes(), (mac / "latest.json").read_bytes())
        self.assertEqual(github.load(mac)["baseline"]["id"], github.load(win)["releaseId"])
        self.assertEqual(github.load(mac)["phase"], "latest")
        self.assertTrue(release.adhoc_feed((mac / "latest-darwin-aarch64.json").read_bytes()))
        with self.assertRaisesRegex(ValueError, "已有同版本"):
            self.pair()

    def test_stale_mac_baseline_cannot_be_merged_after_windows_publication(self):
        read = github.paired_baseline
        def inconsistent(*args, **kw):
            base, raw, old = read(*args, **kw)
            if base and base["tag"] == "v" + VERSION:
                base = dict(base, macSha256="f"*64)
            return base, raw, old
        with patch.object(github, "paired_baseline", inconsistent), self.assertRaisesRegex(ValueError, "基线异常"):
            self.pair()
        self.assertEqual(len(self.hub.records), 2)
        self.assertEqual(self.hub.current["tag_name"], "v" + VERSION)
        self.assertFalse((self.store / ("app-macos-" + VERSION)).exists())

    def test_cancel_and_failed_build_never_create_draft(self):
        self.request.confirm = False
        with patch("sys.stdin.isatty", return_value=True), patch("builtins.input", return_value="no"):
            with self.assertRaisesRegex(ValueError, "取消"):
                self.pair()
        self.actions.run = {"conclusion": "failure"}
        with self.assertRaises(ValueError):
            self.pair()
        self.assertEqual(len(self.hub.records), 1)

    def test_interrupted_first_promotion_does_not_start_second(self):
        self.hub.lost = True
        with self.assertRaises(OSError):
            self.pair()
        self.assertEqual(len(self.hub.records), 2)
        folder = self.store / ("app-" + VERSION)
        self.assertEqual(release.advance(self.hub, folder, github.load(folder)), "latest")
        self.assertEqual(self.hub.current["tag_name"], "v" + VERSION)


real_api = cloud.api
