import json
import os
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import package
import release_batch as release


class BatchTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.entry = {"pluginId": "com.uipilot.notes", "version": "1.0.0",
                      "minimumHostVersion": "0.10.0", "supportedPlatforms": ["windows", "macos"]}

    def test_only_official_unique_and_complete_notes(self):
        pid = self.entry["pluginId"]
        for ids, notes in [([], {}), ([pid, pid], {pid: "x"}), ([pid], {}),
                           ([pid], {pid: "  "}), (["com.uipilot.ocr"], {"com.uipilot.ocr": "x"})]:
            with self.assertRaises(ValueError):
                release.selection(ids, notes)
        with self.assertRaises(ValueError):
            release.parse('{"id":"x","id":"y"}')

    def test_reject_dirty_source_and_changed_revision(self):
        with patch.object(subprocess, "check_output", return_value=" M scripts/package.py"):
            with self.assertRaises(ValueError):
                release.clean_commit(self.root)

    def test_pinned_copy_and_archive_identity(self):
        original = self.root / "a.uipilot-plugin"
        with zipfile.ZipFile(original, "w") as z:
            z.writestr("plugin.json", json.dumps(self.entry))
        directory = self.root / "batch"
        directory.mkdir()
        pinned = release.pin(directory, original, package.hash_file(original))
        original.write_bytes(b"rebuilt")
        self.assertEqual(release.archive_identity(pinned, self.entry), self.entry)
        for field in self.entry:
            with self.subTest(field=field), self.assertRaises(ValueError):
                release.archive_identity(pinned, {**self.entry, field: "bad"})
        with self.assertRaises(ValueError):
            release.pin(directory, original, package.hash_file(pinned))

    def test_credentials_removed_even_on_failure(self):
        with patch.dict(os.environ, {"GH_TOKEN": "secret", "TAURI_SIGNING_PRIVATE_KEY": "secret"}):
            with self.assertRaises(OSError), release.build_scope():
                self.assertNotIn("GH_TOKEN", os.environ)
                self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY", package.build_environment())
                raise OSError()
            self.assertEqual(os.environ["GH_TOKEN"], "secret")

    def test_old_setup_or_non_setup_not_accepted(self):
        req = {"mode": "setup", "edition": "setup", "root": str(self.root),
               "runDirectory": str(self.root), "version": "1.0.0", "productName": "UiPilot", "runId": "r"}
        path = self.root / "UiPilot_0.9.0_x64-setup.exe"
        path.write_bytes(b"old")
        result = {"runId": "r", "state": "Success", "sha256": package.hash_file(path), "artifact": str(path)}
        with self.assertRaises(ValueError):
            package.verify_result(req, result)

    def test_explicit_inputs_only(self):
        for args in [["publish"], ["resume"], ["prepare", "app", "--edition", "release"],
                     ["prepare", "plugins", "--version", "1.2.3"]]:
            with self.subTest(args=args), self.assertRaises(SystemExit):
                release.arguments(args)
        for bad in ("../app-0.2.1", "app-1.2.3-test", "latest"):
            with self.assertRaises(ValueError):
                release.batch_path(self.root, bad)
