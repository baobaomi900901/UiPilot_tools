"""Sign final NSIS artifacts with the pinned Tauri signer, then verify offline."""

import base64
import hashlib
from getpass import getpass
import json
import os
from pathlib import Path
import re
import subprocess

CLI = Path(__file__).resolve().parents[1] / "node_modules/tauri-update-cli/tauri.js"
_VERSION = re.compile(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}")
# Ed25519 public key, SPKI header (RFC 8410). Node is already needed by Tauri.
_CHECK = """
const {createPublicKey,verify} = require('node:crypto');
const [raw, hash, signature, comment, globalSignature] =
  JSON.parse(require('node:fs').readFileSync(0, 'utf8')).map(s => Buffer.from(s, 'base64'));
const key = createPublicKey({type:'spki', format:'der',
  key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),raw])});
if (!verify(null, hash, key, signature) ||
    !verify(null, Buffer.concat([signature,comment]), key, globalSignature)) process.exit(1);
"""


def verify(path: Path, version: str, public_key: str, signature: str) -> None:
    """Verify both minisign signatures, including the signed version field."""
    if not _VERSION.fullmatch(version):
        raise ValueError("无效的主程序版本")
    failure = "主程序签名或版本无效"
    try:
        _, key_line = base64.b64decode(public_key.strip(), validate=True).splitlines()
        _, packet_line, trusted, global_line = base64.b64decode(signature.strip(), validate=True).splitlines()
        key = base64.b64decode(key_line, validate=True)
        packet = base64.b64decode(packet_line, validate=True)
        global_sig = base64.b64decode(global_line, validate=True)
    except (ValueError, TypeError) as error:
        raise ValueError(failure) from error
    prefix = b"trusted comment: "
    comment = trusted.removeprefix(prefix)
    versions = [field for field in comment.split(b"\t") if field.startswith(b"version:")]
    if (len(key) != 42 or key[:2] != b"Ed" or len(packet) != 74 or packet[:2] != b"ED"
            or key[2:10] != packet[2:10] or len(global_sig) != 64
            or not trusted.startswith(prefix) or versions != [b"version:" + version.encode()]):
        raise ValueError(failure)
    digest = hashlib.blake2b()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    values = (key[10:], digest.digest(), packet[10:], comment, global_sig)
    encoded = json.dumps([base64.b64encode(value).decode() for value in values])
    env = {k: v for k, v in os.environ.items() if not k.startswith("TAURI_SIGNING_PRIVATE")}
    if subprocess.run(["node", "-e", _CHECK], input=encoded, text=True, env=env,
                      capture_output=True, timeout=30).returncode:
        raise ValueError(failure)


def sign(path: Path, version: str, public_key: str, *, prompt_password=False) -> str:
    """The CLI reads its signing key only from environment settings."""
    if not _VERSION.fullmatch(version):
        raise ValueError("无效的主程序版本")
    if not (os.environ.get("TAURI_SIGNING_PRIVATE_KEY") or os.environ.get("TAURI_SIGNING_PRIVATE_KEY_PATH")):
        raise ValueError("缺少主程序签名密钥")
    output = Path(str(path) + ".sig")
    if output.exists():
        raise ValueError("签名文件已存在")
    env = os.environ.copy()
    if prompt_password and "TAURI_SIGNING_PRIVATE_KEY_PASSWORD" not in env:
        env["TAURI_SIGNING_PRIVATE_KEY_PASSWORD"] = getpass("主程序签名密码（不回显）：")
    result = subprocess.run(["node", CLI, "signer", "sign", "--app-version", version, path],
                            env=env, capture_output=True, stdin=subprocess.DEVNULL, timeout=180)
    if result.returncode or not output.is_file():
        raise ValueError("主程序签名失败")
    signature = output.read_text(encoding="ascii").strip()
    verify(path, version, public_key, signature)
    return signature
