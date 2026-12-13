"""Exercise the real CLI and catalog verifier against disposable directories."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import macos_update_demo_plugins as demo

ROOT = Path(__file__).resolve().parents[1]


class DemoPlugins(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work, self.feed, self.initial = (Path(temp.name) / name for name in ("work", "feed", "initial"))
        for path in (self.work, self.feed, self.initial):
            path.mkdir()

    def verify(self, wire, public_key, platform="macos"):
        return subprocess.run(
            ["node", "scripts/plugin-catalog.mjs"], cwd=ROOT, capture_output=True,
            text=True, encoding="utf-8", input=json.dumps({
                "repo": "uipilot-test/plugins", "platform": platform, "baseline": wire, "publicKey": public_key,
            }),
        )

    def test_real_signed_feed_two_upgrades_and_one_same_snapshot(self):
        with patch.dict(os.environ, {"NODE_OPTIONS": "--invalid-demo-flag"}):
            key = demo.build(ROOT, self.work, self.feed, self.initial)
        self.assertEqual(len(base64.b64decode(key, validate=True)), 32)
        wire = (self.feed / "plugins-macos.json").read_text(encoding="utf-8")
        result = self.verify(wire, key)
        self.assertEqual(result.returncode, 0, result.stderr)
        catalog = json.loads(result.stdout)
        self.assertEqual((catalog["schemaVersion"], catalog["platform"]), (2, "darwin-aarch64"))
        self.assertEqual(len(catalog["plugins"]), 3)
        self.assertEqual(len(list(self.feed.iterdir())), 4)
        self.assertEqual(len(list(self.initial.iterdir())), 3)
        self.assertEqual({p.name for p in self.work.rglob("*") if p.is_file()}, {"plugin.json", "runtime.js"})
        for entry in catalog["plugins"]:
            plugin = entry["pluginId"]
            self.assertIn(plugin, {"com.uipilot.notes", "com.uipilot.clipboard-history", "com.uipilot.pomodoro"})
            same = plugin == "com.uipilot.pomodoro"
            version = "1.0.0" if same else "1.1.0"
            new = self.feed / f"{plugin}-{version}.uipilot-plugin"
            old = self.initial / f"{plugin}-1.0.0.uipilot-plugin"
            self.assertEqual(entry["url"], f"https://github.com/uipilot-test/plugins/releases/download/{catalog['batchId']}/{new.name}")
            self.assertEqual(entry["size"], new.stat().st_size)
            self.assertEqual(entry["sha256"], hashlib.sha256(new.read_bytes()).hexdigest())
            self.assertNotEqual(entry["sha256"], hashlib.sha256(old.read_bytes()).hexdigest())
            with zipfile.ZipFile(old) as before, zipfile.ZipFile(new) as after:
                for archive, expected in ((before, "1.0.0"), (after, version)):
                    self.assertEqual(set(archive.namelist()), {"plugin.json", "runtime.js"})
                    manifest = json.loads(archive.read("plugin.json"))
                    self.assertEqual(manifest["pluginId"], plugin)
                    self.assertEqual(manifest["version"], expected)
                    self.assertEqual(manifest["permissions"], [])
                    self.assertEqual(manifest["supportedPlatforms"], ["macos"])
                    self.assertIn(f"const BUILD = '{expected}'", archive.read("runtime.js").decode())
                for name in after.namelist():
                    self.assertEqual(before.read(name) == after.read(name), same)
        self.assertNotEqual(self.verify(wire, key, "windows").returncode, 0)
        tampered = json.loads(wire)
        tampered["signature"] = base64.b64encode(bytes(64)).decode()
        self.assertNotEqual(self.verify(json.dumps(tampered), key).returncode, 0)

    def test_reject_shared_outputs_or_reused_workspace(self):
        with self.assertRaises(ValueError):
            demo.build(ROOT, self.work, self.initial, self.initial)
        (self.work / "sentinel").touch()
        with self.assertRaises(ValueError):
            demo.build(ROOT, self.work, self.feed, self.initial)
        self.assertFalse(any(self.feed.iterdir()))
        self.assertFalse(any(self.initial.iterdir()))


if __name__ == "__main__":
    unittest.main()
