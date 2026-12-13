"""Smoke-test a freshly assembled skill as a standalone Windows developer."""

import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
NAME = "uipilot-public-plugin-windows"


class WindowsSkillTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory(prefix="UiPilot SDK ")
        cls.addClassCleanup(folder.cleanup)
        cls.work = Path(folder.name)
        cls.skill = cls.work / NAME
        cls.sdk = cls.skill / "assets/sdk"
        bundle = cls.work / "skill.zip"
        subprocess.run([sys.executable, ROOT / "scripts/package-windows-plugin-skill.py", bundle],
                       cwd=cls.work, check=True)
        with ZipFile(bundle) as archive:
            archive.extractall(cls.work)

    def test_offline_references(self):
        for doc in self.skill.rglob("*.md"):
            for link in re.findall(r"\]\(([^)\n]+)\)", doc.read_text(encoding="utf-8")):
                if not link.startswith(("https://", "http://", "#")):
                    target = (doc.parent / link.split("#")[0]).resolve()
                    self.assertTrue(target.is_relative_to(self.skill.resolve()) and target.exists(),
                                    f"{doc.name} -> {link}")
        for file in ("uipilot-plugin-v1.schema.json", "uipilot-plugin-api-v1.d.ts"):
            path = Path("docs/plugin-sdk") / file
            self.assertEqual((self.sdk / path).read_bytes(), (ROOT / path).read_bytes())

    def deliver(self, *paths, expected=0):
        command = ["node", self.skill / "scripts/deliver.mjs", *paths]
        result = subprocess.run(command, cwd=self.work, capture_output=True, encoding="utf-8")
        self.assertEqual(result.returncode, expected, result.stderr or result.stdout)
        return json.loads(result.stderr if expected else result.stdout)

    def test_bundled_examples(self):
        examples = sorted((self.sdk / "examples/public-plugins").glob("*/package"))
        self.assertTrue(examples)
        for example in examples:
            with self.subTest(example=example.parent.name):
                report = self.deliver(example)
                self.assertTrue(report["valid"])
                self.assertEqual(report["target"]["platform"], "windows")

    def test_plugin_round_trip(self):
        project = self.work / "my plugin"
        shutil.copytree(self.skill / "assets/quickstart", project)
        subprocess.run(["node", "--test", project / "tests/runtime.test.js",
                        self.skill / "assets/panel-actions/list-actions.test.js"],
                       cwd=self.work, check=True)
        source = project / "package"
        output = project / "lettercase.uipilot-plugin"
        report = self.deliver(source, output)
        self.assertEqual(report["sha256"], hashlib.sha256(output.read_bytes()).hexdigest())
        with ZipFile(output) as archive:
            self.assertEqual(set(archive.namelist()), {"plugin.json", "runtime.js"})
            for path in archive.namelist():
                self.assertEqual(archive.read(path), (source / path).read_bytes())
        self.assertEqual(self.deliver(source, output, expected=1)["error"]["code"], "OUTPUT_EXISTS")
        self.assertEqual(report["sha256"], hashlib.sha256(output.read_bytes()).hexdigest())

        manifest = source / "plugin.json"
        data = json.loads(manifest.read_bytes())
        data["minimumHostVersion"] = "0.9.0"
        manifest.write_text(json.dumps(data), encoding="utf-8")
        rejected = project / "rejected.uipilot-plugin"
        errors = self.deliver(source, rejected, expected=1)["issues"]
        self.assertIn("API_INCOMPATIBLE", [item["code"] for item in errors])
        self.assertFalse(rejected.exists())


if __name__ == "__main__":
    unittest.main()
