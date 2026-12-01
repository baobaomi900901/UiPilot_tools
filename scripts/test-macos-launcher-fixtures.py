"""Check that the three Mac launcher demos use the current reference plugin resources."""

import json
from pathlib import Path
import re
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]


class LauncherFixtures(unittest.TestCase):
    def test_mounted_archives_match_reference_sources(self):
        driver = (ROOT / "src-tauri/src/local_launcher_smoke.rs").read_text()
        fixtures = re.findall(r'\(\s*"(com\.uipilot\.demo-[^"]+)"\s*,\s*include_bytes!\(\s*"([^"]+)"', driver)
        self.assertCountEqual([name for name, _ in fixtures],
                              ["com.uipilot.demo-return", "com.uipilot.demo-panel", "com.uipilot.demo-win"])
        for name, relative in fixtures:
            with self.subTest(plugin=name):
                source = ROOT / "examples/public-plugins" / name / "package"
                manifest = json.loads((source / "plugin.json").read_bytes())
                if "macos" not in manifest["supportedPlatforms"]:
                    manifest["supportedPlatforms"].append("macos")
                with zipfile.ZipFile(ROOT / "src-tauri/src" / relative) as archive:
                    files = [entry.filename for entry in archive.infolist() if not entry.is_dir()]
                    expected = [p.relative_to(source).as_posix() for p in source.rglob("*")
                                if p.is_file() and not any(part.startswith(".") for part in p.relative_to(source).parts)]
                    self.assertCountEqual(files, expected)
                    self.assertEqual(json.loads(archive.read("plugin.json")), manifest)
                    for path in files:
                        if path != "plugin.json":
                            self.assertEqual(archive.read(path), (source / path).read_bytes(), path)


if __name__ == "__main__":
    unittest.main()
