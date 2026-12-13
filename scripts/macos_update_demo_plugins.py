"""Offline fixtures for the isolated macOS update demo. Never signs releases."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import zipfile

# Keep the key pair in one Node process. The catalog writer verifies its own
# signature before returning. Only the wire catalog and public key leave it.
_SIGN = """
import { generateKeyPairSync } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createCatalog } from './scripts/plugin-catalog.mjs';
const keys = generateKeyPairSync('ed25519');
const x = keys.publicKey.export({format: 'jwk'}).x;
const publicKey = Buffer.from(x, 'base64url').toString('base64');
const wire = createCatalog({
  platform: 'macos', repo: 'uipilot-test/plugins', batchId: 'plugins-20261213-01',
  changes: JSON.parse(readFileSync(0, 'utf8')), publicKey, privateKey: keys.privateKey
});
process.stdout.write(JSON.stringify({publicKey, wire}));
"""


def build(root: Path, work: Path, feed: Path, initial: Path) -> str:
    """Build two version updates and one same-content source switch, offline."""
    root, work, feed, initial = (p.resolve() for p in (root, work, feed, initial))
    if len({work, feed, initial}) != 3 or any(work.iterdir()):
        raise ValueError("演示插件需要独立的临时目录和输出目录。")

    def node(*args, stdin=""):
        return subprocess.run(
            ["node", *args], cwd=root, input=stdin, env={"PATH": os.environ["PATH"]},
            check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8",
        ).stdout

    cli = root / "packages/plugin-cli/dist/cli.mjs"
    if not cli.is_file():
        node("packages/plugin-cli/scripts/build.mjs")
    source = root / "examples/public-plugins/com.uipilot.demo-settings/package"
    template = json.loads((source / "plugin.json").read_text(encoding="utf-8"))
    runtime = (source / "runtime.js").read_text(encoding="utf-8")
    if template["permissions"] or "const BUILD = '1.0.0'" not in runtime:
        raise ValueError("设置示例的权限或版本标记已变更，请核对演示插件。")
    profile = ["--platform", "macos", "--profile", "macos-signed"]
    changes = []
    for suffix, label in (("notes", "笔记"), ("clipboard-history", "剪贴板"), ("pomodoro", "番茄钟")):
        plugin = "com.uipilot." + suffix
        binding_only = suffix == "pomodoro"
        for stage, output in (("manual", initial), ("signed", feed)):
            version = "1.0.0" if output == initial or binding_only else "1.1.0"
            package = work / stage / plugin
            package.mkdir(parents=True)
            manifest = {
                **template,
                "pluginId": plugin, "version": version, "supportedPlatforms": ["macos"],
                "name": f"demo 隔离验收 · {label}",
                "description": "仅供更新测试。读取本地普通设置，不提供实际业务功能。",
                "command": {**template["command"], "defaultName": "demo-" + suffix},
            }
            (package / "plugin.json").write_text(
                json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8",
            )
            (package / "runtime.js").write_text(
                runtime.replace("const BUILD = '1.0.0'", f"const BUILD = '{version}'"), encoding="utf-8",
            )
            archive = output / f"{plugin}-{version}.uipilot-plugin"
            node(cli, "pack", package, "--output", archive, *profile)
            if output == initial and binding_only:
                # Even if a catalog was checked before import, this manual
                # archive must not auto-bind. Its installed files stay identical.
                with zipfile.ZipFile(archive, "a") as manual:
                    manual.comment = b"UiPilot isolated manual import"
                node(cli, "validate", archive, *profile)
        data = archive.read_bytes()
        changes.append({
            **{k: manifest[k] for k in ("pluginId", "version", "minimumHostVersion", "supportedPlatforms")},
            "size": len(data), "sha256": hashlib.sha256(data).hexdigest(),
            "notes": "演示同版本切换来源，保留现有设置。" if binding_only else "演示版本升级，保留现有设置。",
        })
    signed = json.loads(node("--input-type=module", "-e", _SIGN, stdin=json.dumps(changes)))
    with (feed / "plugins-macos.json").open("x", encoding="utf-8") as catalog:
        catalog.write(signed["wire"])
    return signed["publicKey"]
