from pathlib import Path
import hashlib
import json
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
        assets = self.root / "third-party/screenshot-components"
        assets.mkdir(parents=True)
        self.asset = assets / "provider.zip"
        with zipfile.ZipFile(self.asset, "w") as archive:
            archive.writestr("bin/helper", b"verified")
        self.spec = {"version": "1", "asset": self.asset.name,
                     "sha256": hashlib.sha256(self.asset.read_bytes()).hexdigest(),
                     "files": {"bin/helper": hashlib.sha256(b"verified").hexdigest()}}
        self.write_lock()

    def write_lock(self):
        lock = {"mac_acc": self.spec}
        (self.root / "third-party/screenshot-components.lock.json").write_text(json.dumps(lock))

    def test_reuse_works_offline_directly_from_checkout(self):
        with patch("subprocess.run", side_effect=AssertionError("Unexpected subprocess")):
            with unpack_component(self.root, "mac_acc") as (path, _):
                self.assertEqual((path / "bin/helper").read_bytes(), b"verified")

    def test_missing_or_damaged_archive_fails_before_extracting(self):
        self.asset.write_bytes(b"wrong zip")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("unverified archive reached packager")
        self.asset.unlink()
        with self.assertRaisesRegex(ValueError, "仓库内缺少"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("missing asset reached packager")

    def test_rejects_wrong_binary_hash(self):
        self.spec["files"]["bin/helper"] = "0" * 64
        self.write_lock()
        with self.assertRaisesRegex(ValueError, "bin/helper"):
            with unpack_component(self.root, "mac_acc"):
                self.fail("unverified binary reached packager")
