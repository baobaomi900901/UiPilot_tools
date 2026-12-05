#!/usr/bin/env python3
"""Build the internal normal-launcher macOS screenshot candidate."""
import argparse
import json
import os
from pathlib import Path
import platform
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
G0 = runpy.run_path(str(ROOT / "scripts/build-macos-g0-validator.py"))
sha = G0["sha"]
run = G0["run"]
PIN = G0["MANIFEST_PINS"][G0["CANDIDATE2_VERSION"]]


def stage_provider(source, from_app, dest):
    contents = source / "Contents"
    resources = contents / "Resources/mac-acc-provider" if from_app else source
    if sha(resources / "manifest.json") != PIN:
        raise ValueError("Unreviewed screenshot Provider manifest")
    manifest = json.loads((resources / "manifest.json").read_bytes())
    if not from_app:
        G0["validate_package"](source)
    for name in [*manifest["files"], "manifest.json", "SHA256SUMS"]:
        original = contents / "Helpers/mac-acc-provider" if from_app and name == "bin/mac-acc-provider" else resources / name
        target = dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        if original.is_symlink():
            raise ValueError("Unexpected Provider symlink")
        shutil.copy2(original, target)
    return G0["validate_package"](dest)


def build(source, from_app, output):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("Build on an Apple Silicon Mac")
    if output.exists() or output.is_symlink():
        raise ValueError("Use a new delivery path")
    if run(["git", "status", "--porcelain"]):
        raise ValueError("Commit the candidate source before building a delivery")
    commit = run(["git", "rev-parse", "HEAD"])
    env = os.environ.copy()
    if "UIPILOT_G0_CANDIDATE2_DIR" in env:
        raise ValueError("Offline contract inputs cannot be used for delivery")
    env["MACOSX_DEPLOYMENT_TARGET"] = "15.7.4"
    cargo = json.loads(run(["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1",
                            "--manifest-path", "src-tauri/Cargo.toml"], env=env))
    app_name = "UiPilot_tools.app"
    built_app = Path(cargo["target_directory"]) / "aarch64-apple-darwin/release/bundle/macos" / app_name
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="uipilot-screenshot-", dir=output.parent) as directory:
        temp = Path(directory)
        provider = temp / "provider"
        manifest = stage_provider(source, from_app, provider)
        provider_bin = provider / "bin/mac-acc-provider"
        run(["codesign", "--verify", "--strict", provider_bin], env=env)
        env["UIPILOT_G0_PROVIDER_PACKAGE"] = str(provider)
        command = [
            "npm", "run", "tauri", "--", "build", "--target", "aarch64-apple-darwin",
            "--features", "macos-screenshot-elements,macos-find-preview,macos-login-item-preview,macos-plugin-runtime-acceptance",
            "--bundles", "app", "--config", "src-tauri/tauri.macos-screenshot.conf.json",
            "--config", "src-tauri/tauri.macos-find-documents.conf.json",
        ]
        print("Building UiPilot macOS launcher with screenshot element selection", flush=True)
        subprocess.run(command, cwd=ROOT, env=env, check=True)

        stage = temp / "delivery"
        stage.mkdir()
        app = stage / app_name
        run(["ditto", built_app, app], env=env)
        helper = app / "Contents/Helpers/mac-acc-provider"
        helper.parent.mkdir(exist_ok=True)
        shutil.copy2(provider_bin, helper)
        resources = app / "Contents/Resources/mac-acc-provider"
        shutil.copytree(provider, resources, ignore=shutil.ignore_patterns("bin"))
        run(["codesign", "--force", "--sign", "-", "--identifier", "dev.macacc.provider", "--timestamp=none", helper], env=env)
        if sha(helper) != manifest["binary"]["sha256"]:
            raise ValueError("Embedded helper hash differs from the host pin")
        helper_signing = G0["signing"](helper, env)
        if helper_signing["signature"] != "adhoc" or helper_signing["identifier"] != "dev.macacc.provider" or helper_signing["entitlements"]:
            raise ValueError("Unexpected helper signature")
        run(["codesign", "--force", "--sign", "-", "--timestamp=none", "--entitlements",
             ROOT / "src-tauri/FindDocuments.entitlements", app], env=env)
        run(["codesign", "--verify", "--deep", "--strict", app], env=env)
        print(run(["node", "scripts/verify-macos-bundle.mjs", "--documents", app], env=env))
        if run(["git", "rev-parse", "HEAD"]) != commit or run(["git", "status", "--porcelain"]):
            raise ValueError("Source changed during the build")

        inventory = {str(path.relative_to(app)): sha(path) for path in sorted(app.rglob("*")) if path.is_file()}
        delivery = {
            "app": str(output / app_name), "source_commit": commit, "source_dirty": False,
            "provider_manifest_sha256": PIN, "upstream_helper_sha256": manifest["binary"]["sha256"],
            "embedded_helper_sha256": sha(helper), "helper_signing": helper_signing,
            "host_signing": G0["signing"](app, env), "validation_stage": "g0_pending",
            "redistribution": "uipilot_internal_only", "files": inventory,
        }
        record = stage / "delivery.json"
        record.write_text(json.dumps(delivery, ensure_ascii=False, indent=2) + "\n")
        (stage / "delivery.sha256").write_text(f"{sha(record)}  delivery.json\n")
        stage.rename(output)
    print(f"Built and verified {output / app_name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--provider", type=Path, help="reviewed candidate-2 Provider package")
    source.add_argument("--reviewed-g0-app", type=Path, help="existing G0 app containing the exact reviewed package")
    parser.add_argument("--output", type=Path, required=True, help="new delivery directory")
    args = parser.parse_args()
    try:
        build((args.provider or args.reviewed_g0_app).resolve(strict=True),
              args.reviewed_g0_app is not None, args.output.expanduser().absolute())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n{getattr(error, 'output', '') or ''}")
