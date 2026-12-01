"""Publish the business plugin bytes exercised by the local Mac launcher, with a source parity check."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import zipfile


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "src-tauri/tests/fixtures/launcher-local-qa"
BUSINESS = ("clipboard-history", "notes", "ocr", "pomodoro", "translate")


def read_package(path):
    with zipfile.ZipFile(path) as archive:
        members = [entry for entry in archive.infolist() if not entry.is_dir()]
        files = {entry.filename: archive.read(entry) for entry in members}
    if len(files) != len(members):
        raise ValueError(f"Duplicate archive member in {path}")
    return json.loads(files.pop("plugin.json")), files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("standard_archives", type=Path)
    parser.add_argument("new_output_directory", type=Path)
    parser.add_argument("--desktop-candidates", action="store_true",
                        help="Publish one identical candidate archive per plugin for both Windows and signed Mac")
    args = parser.parse_args()
    shared = args.standard_archives.resolve(strict=True)
    output = args.new_output_directory.resolve()
    subprocess.run(["node", ROOT / "scripts/desktop-business-archives.mjs", "verify", shared, "windows"], check=True)
    subprocess.run(["node", ROOT / "scripts/desktop-business-archives.mjs", "verify", shared, "macos"], check=True)
    fixtures = {}
    for path in FIXTURES.glob("*.uipilot-plugin"):
        with zipfile.ZipFile(path) as archive:
            plugin = json.loads(archive.read("plugin.json"))["pluginId"]
        if plugin in fixtures:
            raise ValueError(f"Ambiguous launcher fixture for {plugin}")
        fixtures[plugin] = path

    packages = []
    for name in BUSINESS:
        standard = shared / f"{name}.uipilot-plugin"
        manifest, payload = read_package(standard)
        plugin = f"com.uipilot.{name}"
        source = ROOT / "examples/public-plugins" / plugin / "package"
        resources = {p.relative_to(source).as_posix(): p.read_bytes() for p in source.rglob("*") if p.is_file()}
        source_manifest = json.loads(resources.pop("plugin.json"))
        if manifest != source_manifest or payload != resources:
            raise ValueError(f"Standard archive differs from maintained package for {plugin}")
        mac_qa = fixtures.get(plugin, standard)
        expected = dict(manifest, supportedPlatforms=list(dict.fromkeys([*manifest["supportedPlatforms"], "macos"])))
        qa_manifest, qa_payload = read_package(mac_qa)
        if qa_manifest != expected or qa_payload != payload:
            raise ValueError(f"Launcher fixture differs from current standard package for {plugin}")
        candidate = standard if "macos" in manifest["supportedPlatforms"] else mac_qa
        suffix = "" if candidate == standard else "-mac-qa"
        if args.desktop_candidates:
            suffix = "-desktop-candidate"
        packages.append((candidate, f"{plugin}-{manifest['version']}{suffix}.uipilot-plugin"))

    output.mkdir()
    try:
        sums = []
        for source, name in packages:
            published = output / name
            shutil.copyfile(source, published)
            if args.desktop_candidates:
                cli = ["node", ROOT / "packages/plugin-cli/dist/cli.mjs", "validate", published]
                for profile in (["--platform", "windows"], ["--platform", "macos", "--profile", "macos-signed"]):
                    report = json.loads(subprocess.check_output([*cli, *profile, "--json"]))
                    identity = report["plugin"]
                    if (not report["valid"] or name != f"{identity['pluginId']}-{identity['version']}-desktop-candidate.uipilot-plugin"):
                        raise ValueError(f"Unexpected candidate identity: {published}")
            sums.append(f"{hashlib.sha256((output / name).read_bytes()).hexdigest()}  {name}\n")
        (output / "SHA256SUMS").write_bytes("".join(sums).encode("utf-8"))
    except BaseException:
        # This invocation owns the directory exclusively after mkdir succeeded.
        shutil.rmtree(output)
        raise


if __name__ == "__main__":
    main()
