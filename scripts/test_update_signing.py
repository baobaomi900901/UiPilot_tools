"""Generate a real, non-executable Tauri release fixture for the Rust tests."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from update_signing import CLI, sign, verify


def fixture(directory: Path):
    sample = directory / "sample.bin"
    sample.write_bytes(b"not an executable\n")
    key = directory / "test.key"
    env = {k: v for k, v in os.environ.items() if not k.startswith("TAURI_SIGNING_PRIVATE")}
    for name in ("test.key", "other.key"):
        subprocess.run(["node", CLI, "signer", "generate", "--ci", "-w", directory / name],
                       check=True, env=env, capture_output=True)
    public = (directory / "test.key.pub").read_text().strip()
    env["TAURI_SIGNING_PRIVATE_KEY_PATH"] = str(key)
    with patch.dict(os.environ, env, clear=True):
        signature = sign(sample, "300.2.1", public)
    manifest = {"version": "300.2.1", "platforms": {"windows-x86_64": {
        "url": "https://github.com/uipilot-test/app/releases/download/v300.2.1/sample.bin",
        "signature": signature,
    }}}
    (directory / "latest.json").write_text(json.dumps(manifest))
    legacy = directory / "legacy.bin"
    legacy.write_bytes(sample.read_bytes())
    subprocess.run(["node", CLI, "signer", "sign", legacy], stdin=subprocess.DEVNULL,
                   env=env, check=True, capture_output=True)
    return sample, public, signature


class AppSigningTests(unittest.TestCase):
    def test_signature_binds_content_version_and_key(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            sample, public, signature = fixture(root)
            other = (root / "other.key.pub").read_text().strip()
            legacy = (root / "legacy.bin.sig").read_text().strip()
            verify(sample, "300.2.1", public, signature)
            for version, key, sig in [
                ("300.2.2", public, signature),
                ("300.2.1", other, signature),
                ("300.2.1", public, legacy),
                ("300.2.1", public, "not a signature"),
            ]:
                with self.subTest(version=version), self.assertRaises(ValueError):
                    verify(sample, version, key, sig)
            sample.write_bytes(b"Not an executable\n")
            with self.assertRaises(ValueError):
                verify(sample, "300.2.1", public, signature)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--fixture":
        fixture(Path(sys.argv[2]))
    else:
        unittest.main()
