from pathlib import Path
import hashlib
import json
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from screenshot_artifacts import unpack_component


class ScreenshotArtifactTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.asset = self.root / "upstream.zip"
        with zipfile.ZipFile(self.asset, "w") as archive:
            archive.writestr("bin/helper", b"verified")
        self.spec = {"version": "1", "asset": self.asset.name,
                     "sha256": hashlib.sha256(self.asset.read_bytes()).hexdigest(),
                     "files": {"bin/helper": hashlib.sha256(b"verified").hexdigest()}}
        (self.root / "third-party").mkdir()
        self.write_lock()

    def write_lock(self):
        lock = {"repository": "team/artifacts", "release": "v1", "mac_acc": self.spec}
        (self.root / "third-party/screenshot-components.lock.json").write_text(json.dumps(lock))

    def download(self, argv):
        self.assertEqual(argv[:-2], ["gh", "release", "download", "v1", "--repo",
                                     "github.com/team/artifacts", "--pattern", self.asset.name])
        self.assertEqual(argv[-2], "--output")
        shutil.copyfile(self.asset, argv[-1])
        return subprocess.CompletedProcess(argv, 0)

    @patch("shutil.which", return_value="gh")
    def test_download_then_reuse_without_gh(self, _):
        with patch("subprocess.run", side_effect=self.download) as command:
            with unpack_component(self.root, "mac_acc") as (path, _):
                self.assertEqual((path / "bin/helper").read_bytes(), b"verified")
            command.assert_called_once()
        with patch("shutil.which", return_value=None), unpack_component(self.root, "mac_acc") as (path, _):
            self.assertTrue((path / "bin/helper").is_file())

    @patch("shutil.which", return_value="gh")
    def test_download_rejects_wrong_hash_before_extracting(self, _):
        self.asset.write_bytes(b"wrong zip")
        with patch("subprocess.run", side_effect=self.download), self.assertRaisesRegex(ValueError, "SHA-256"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("unverified archive reached packager")
        self.assertFalse(list((self.root / "artifacts/provider-build/downloads").glob("*.zip")))

    @patch("shutil.which", return_value="gh")
    def test_rejects_wrong_binary_hash_and_denied_access(self, _):
        self.spec["files"]["bin/helper"] = "0" * 64
        self.write_lock()
        with patch("subprocess.run", return_value=subprocess.CompletedProcess([], 1)), self.assertRaisesRegex(ValueError, "读取权限"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("inaccessible asset reached packager")
        with patch("subprocess.run", side_effect=self.download), self.assertRaisesRegex(ValueError, "bin/helper"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("unverified binary reached packager")
