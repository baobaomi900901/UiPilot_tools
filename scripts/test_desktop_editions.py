from datetime import date
import unittest

from desktop_editions import is_development_version, resolve_versions


class DesktopEditionTests(unittest.TestCase):
    def test_test_edition_keeps_display_padding_but_uses_valid_semver(self):
        for day, internal, display in (
            (date(2026, 1, 2), "0.22.1-test.26.1.2", "0.22.1_test_26.01.02"),
            (date(2000, 12, 31), "0.22.1-test.0.12.31", "0.22.1_test_00.12.31"),
        ):
            with self.subTest(day=day):
                self.assertEqual(resolve_versions("test", "0.22.1", day=day), (internal, display))
                self.assertTrue(is_development_version(internal))
        self.assertTrue(is_development_version("0.22.1-dev"))
        self.assertFalse(is_development_version("0.22.1"))

    def test_official_version_validation(self):
        for edition in ("release", "setup"):
            self.assertEqual(resolve_versions(edition, "0.22.1"), ("0.22.1", "0.22.1"))
            self.assertEqual(resolve_versions(edition, "0.22.1", "65535.0.1"), ("65535.0.1", "65535.0.1"))
            for version in ("00.2.1", "1.2.3-test", "65536.0.1", "1/2.3.4", ""):
                with self.subTest(edition=edition, version=version), self.assertRaises(ValueError):
                    resolve_versions(edition, "0.22.1", version)
        with self.assertRaises(ValueError):
            resolve_versions("test", "0.22.1", "1.2.3")
