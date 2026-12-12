"""Real local signatures, disposable non-executable bytes, no HTTP or installer."""
import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import github_releases as github
import package
import release_batch as release
from test_github_releases import LocalHub
import update_signing


class DeliveryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()  # Darwin temporary directories often start at /var (a system symlink).
        self.app = LocalHub("test/app")
        self.plugins = LocalHub("test/plugins")
        self.store = self.root / "store"
        self.store.mkdir()
        self.notes = "com.uipilot.notes"
        self.key = self.root / "plugin.pem"
        with release.build_scope():
            pubkey = subprocess.check_output(["node", "-e", """
                const {publicKey, privateKey} = require('node:crypto').generateKeyPairSync('ed25519');
                require('node:fs').writeFileSync(process.argv[1], privateKey.export({type:'pkcs8', format:'pem'}));
                console.log(Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'));
            """, self.key], text=True).strip()
            subprocess.run(["node", update_signing.CLI, "signer", "generate", "--ci", "-w", self.root / "app.key"],
                           capture_output=True, check=True)
        for key in list(os.environ):
            if key.startswith("TAURI_SIGNING_PRIVATE"):
                self.enter_environment_cleanup(key)
        env = patch.dict(os.environ, {
            "TAURI_SIGNING_PRIVATE_KEY_PATH": str(self.root / "app.key"),
            "UIPILOT_APP_UPDATE_PUBKEY": (self.root / "app.key.pub").read_text().strip(),
            "UIPILOT_PLUGIN_SIGNING_KEY_FILE": str(self.key),
            "UIPILOT_PLUGIN_UPDATE_PUBKEY": pubkey,
        })
        env.start()
        self.addCleanup(env.stop)
        for pid in release.OFFICIAL:
            self.source(pid, "1.0.0", "1.0.0")

    def test_both_public_keys_and_destinations_are_checked_before_publication(self):
        with patch.dict(os.environ, {"UIPILOT_APP_RELEASE_REPO": self.app.repo,
                                     "UIPILOT_PLUGIN_RELEASE_REPO": self.plugins.repo}):
            self.assertEqual(release.release_config()["app"], self.app.repo)
            key = "UIPILOT_PLUGIN_UPDATE_PUBKEY"
            value = os.environ[key]
            os.environ[key] += "\n"
            self.assertEqual(package.build_environment()[key], value)
            for invalid in ["bad-key", "AA==", os.environ["UIPILOT_APP_UPDATE_PUBKEY"]]:
                os.environ[key] = invalid
                with self.assertRaises(ValueError):
                    release.release_config()

    def enter_environment_cleanup(self, key):
        value = os.environ.pop(key)
        self.addCleanup(os.environ.__setitem__, key, value)

    def source(self, pid, version, minimum):
        directory = self.root / release.OFFICIAL[pid]
        directory.mkdir(exist_ok=True, parents=True)
        package.write_json(directory / "plugin.json", {
            "pluginId": pid, "version": version, "minimumHostVersion": minimum,
            "supportedPlatforms": ["windows", "macos"]})

    def pack(self, sources):
        output = Path(tempfile.mkdtemp(dir=self.root))
        sums = []
        for source in sources:
            manifest = package.manifest(source)
            name = f"{manifest['pluginId']}-{manifest['version']}.uipilot-plugin"
            with zipfile.ZipFile(output / name, "w") as archive:
                archive.write(source / "plugin.json", "plugin.json")
            sums.append(f"{package.hash_file(output / name)}  {name}\n")
        (output / "SHA256SUMS").write_text("".join(sums))
        return output

    @staticmethod
    def setup_sample(root, directory, version):
        path = directory / f"UiPilot_tools_{version}_x64-setup.exe"
        path.write_bytes(b"non executable test data")
        return path

    def deliver(self, hub, version=None, ids=None):
        args = argparse.Namespace(channel="app" if version else "plugins",
                                  notes="Windows" if version else {pid: pid for pid in ids},
                                  plugin=ids, version=version, initialize=not hub.current)
        with patch.object(release, "clean_commit", return_value="b" * 40), \
                patch.object(release, "build_setup", self.setup_sample):
            directory = release.prepare(self.root, self.store, hub, args, self.pack)
        batch = github.load(directory)
        self.assertEqual(release.advance(hub, directory, batch), "draft")
        release.verify_batch(directory, github.load(directory))
        self.assertEqual(release.advance(hub, directory, batch, True), "latest")
        return directory

    def test_repository_archives_match_the_signed_catalog(self):
        # Real packer, real checked-in packages, temporary key, in-memory publisher.
        pack = runpy.run_path(str(release.SCRIPTS / "build-desktop.py"))["build_plugins"]
        self.pack = pack
        pack.__globals__["OUTPUT"] = self.root / "packed"
        self.root = release.SCRIPTS.parent
        directory = self.deliver(self.plugins, ids=list(release.OFFICIAL))
        raw = (directory / "plugins.json").read_bytes()
        entries = json.loads(release.catalog(self.plugins.repo, raw))["plugins"]
        self.assertEqual({entry["pluginId"] for entry in entries}, set(release.OFFICIAL))
        for entry in entries:
            path = directory / entry["url"].split("/")[-1]
            self.assertEqual(package.hash_file(path), entry["sha256"])
            release.archive_identity(path, entry)

    def test_independent_latest_and_host_gate(self):
        app = self.deliver(self.app, version="1.0.0")
        first = self.deliver(self.plugins, ids=list(release.OFFICIAL))
        self.source(self.notes, "1.0.1", "1.0.0")
        second = self.deliver(self.plugins, ids=[self.notes])
        self.assertEqual(self.app.publications, 1)
        self.assertEqual(len(self.plugins.current["assets"]), 2)
        self.source(self.notes, "1.0.2", "1.1.0")
        third = self.deliver(self.plugins, ids=[self.notes])
        def entries(directory):
            raw = (directory / "plugins.json").read_bytes()
            return json.loads(release.catalog(self.plugins.repo, raw))["plugins"]
        old, intermediate, latest = map(entries, (first, second, third))
        self.assertEqual(old[1:], latest[1:])
        self.assertEqual(intermediate[0]["version"], "1.0.1")
        old_host = package.read_json(app / "latest.json")["version"]
        self.assertLess(old_host, latest[0]["minimumHostVersion"])
        new_app = self.deliver(self.app, version="1.1.0")
        self.assertEqual(package.read_json(new_app / "latest.json")["version"], latest[0]["minimumHostVersion"])
        self.assertEqual(self.plugins.current["tag_name"], third.name)
        with self.assertRaises(ValueError):
            self.deliver(self.plugins, ids=[self.notes])
        self.assertEqual(self.plugins.publications, 3)

    def test_retained_plugins_must_still_match_the_public_archive(self):
        first = self.deliver(self.plugins, ids=list(release.OFFICIAL))
        self.source(self.notes, "1.0.1", "1.0.0")
        second = self.deliver(self.plugins, ids=[self.notes])
        batch = github.load(second)
        retained = next(a for a in self.plugins.records[1]["assets"] if "pomodoro" in a["name"])
        def download(record, name, size, *, public=False, latest=False):
            self.assertTrue(public and not latest)
            self.assertEqual(record["tag_name"], first.name)
            return next(a["data"] for a in self.plugins.records[1]["assets"] if a["name"] == name)
        with patch.object(self.plugins, "read", side_effect=download) as fetch:
            release.verify_batch(second, batch, hub=self.plugins)
            self.assertEqual(fetch.call_count, len(release.OFFICIAL) - 1)
            retained["data"] = bytes(len(retained["data"]))
            with self.assertRaisesRegex(ValueError, "pomodoro"):
                release.verify_batch(second, batch, hub=self.plugins)

    def test_invalid_second_archive_stops_before_draft(self):
        original = self.pack
        def corrupt(sources):
            output = original(sources)
            (output / "com.uipilot.pomodoro-1.0.0.uipilot-plugin").write_bytes(b"bad")
            return output
        self.pack = corrupt
        with self.assertRaises(ValueError):
            self.deliver(self.plugins, ids=[self.notes, "com.uipilot.pomodoro"])
        self.assertFalse(self.plugins.records)
        self.assertFalse(list(self.store.iterdir()))
