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

    def test_local_settings_supply_paths_only_during_release(self):
        keys = self.root / "my keys"
        keys.mkdir()
        (keys / "app.key.pub").write_text("app-public\n")
        (keys / "plugin.pub").write_text("plugin-public")
        config = {"app": "test/app", "plugins": "test/plugins", "signing_directory": str(keys)}
        package.write_json(self.root / ".uipilot-local.json", {"windows_release": config})
        with patch.dict(os.environ, {}, clear=True):
            with release.local_settings(self.root):
                self.assertEqual(os.environ["UIPILOT_APP_RELEASE_REPO"], "test/app")
                self.assertEqual(os.environ["UIPILOT_PLUGIN_RELEASE_REPO"], "test/plugins")
                self.assertEqual(os.environ["UIPILOT_APP_UPDATE_PUBKEY"], "app-public")
                self.assertEqual(os.environ["UIPILOT_PLUGIN_UPDATE_PUBKEY"], "plugin-public")
                self.assertEqual(os.environ["TAURI_SIGNING_PRIVATE_KEY_PATH"], str(keys / "app.key"))
                self.assertEqual(os.environ["UIPILOT_PLUGIN_SIGNING_KEY_FILE"], str(keys / "plugin.pem"))
                self.assertNotIn("GH_TOKEN", os.environ)
                self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY_PATH", package.build_environment())
            self.assertNotIn("UIPILOT_APP_RELEASE_REPO", os.environ)
            self.assertNotIn("UIPILOT_PLUGIN_SIGNING_KEY_FILE", os.environ)
            config["GH_TOKEN"] = "not allowed"
            package.write_json(self.root / ".uipilot-local.json", {"windows_release": config})
            with self.assertRaises(ValueError), release.local_settings(self.root):
                self.fail("should reject secret fields")

    def test_interactive_auth_is_only_for_the_selected_release(self):
        from argparse import Namespace
        for channel in ("plugins", "app"):
            args = Namespace(action="prepare", channel=channel)
            repos = {"app": "test/app", "plugins": "test/plugins"}
            with patch.dict(os.environ, {}, clear=True), \
                    patch.object(release, "release_config", return_value=repos), \
                    patch.object(release.sys, "stdin") as stdin, \
                    patch.object(release.sys, "stderr") as stderr, \
                    patch.object(release, "getpass", return_value="temporary") as prompt, \
                    patch.object(release.github, "GitHub") as hub:
                stdin.isatty.return_value = False
                with self.assertRaises(ValueError):
                    release.run_release(args, self.root, self.root, None)
                prompt.assert_not_called()
                hub.assert_not_called()
                stdin.isatty.return_value = stderr.isatty.return_value = True
                hub.return_value.require_public_repo.side_effect = OSError("offline")
                with self.assertRaises(OSError):
                    release.run_release(args, self.root, self.root, None)
                hub.assert_called_once_with(repos[channel], "temporary")
                self.assertEqual(args.prompt_password, channel == "app")
                self.assertNotIn("GH_TOKEN", os.environ)

    def test_password_prompt_only_supplies_signer_process(self):
        with patch.dict(os.environ, {"TAURI_SIGNING_PRIVATE_KEY_PATH": "test.key"}, clear=True), \
                patch.object(release.update_signing, "getpass", return_value="temporary") as prompt, \
                patch.object(subprocess, "run") as run:
            run.return_value.returncode = 1
            with self.assertRaises(ValueError):
                release.update_signing.sign(self.root / "test.bin", "1.0.0", "test", prompt_password=True)
            prompt.assert_called_once()
            self.assertEqual(run.call_args.kwargs["env"]["TAURI_SIGNING_PRIVATE_KEY_PASSWORD"], "temporary")
            self.assertNotIn("temporary", str(run.call_args.args))
            self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", os.environ)

    def test_no_local_config_leaves_environment_alone(self):
        with patch.dict(os.environ, {"UIPILOT_APP_RELEASE_REPO": "test/app"}):
            with release.local_settings(self.root):
                self.assertEqual(os.environ["UIPILOT_APP_RELEASE_REPO"], "test/app")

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
