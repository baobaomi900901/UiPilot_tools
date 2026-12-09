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
import sys
import tempfile

from desktop_editions import is_development_version
from mac_app_receipt import APP_SUMMARY_PREFIX, app_receipt, format_app_receipt

ROOT = Path(__file__).resolve().parent.parent
G0 = runpy.run_path(str(ROOT / "scripts/build-macos-g0-validator.py"))
sha = G0["sha"]
run = G0["run"]
PIN = G0["MANIFEST_PINS"][G0["CANDIDATE2_VERSION"]]
FINDER_PIN = "7bc6dc0d33f6cf18fe54312e4cbb56c2319472ed369a35538072027385fc675d"
FINDER_BINARY_PIN = "9affc745bbc769a15a7c304e80f6dc02a772088a5a849186d8cc9e6306ead416"


def stage_package(source, from_app, dest, basename, resource, pin, binary_pin=None):
    contents = source / "Contents"
    resources = contents / "Resources" / resource if from_app else source
    if sha(resources / "manifest.json") != pin:
        raise ValueError(f"Unreviewed {resource} manifest")
    manifest = json.loads((resources / "manifest.json").read_bytes())
    binary = manifest["binary"]
    expected_id = "dev.macacc.provider" if basename == "mac-acc-provider" else "dev.macacc.hover-preview"
    if (binary["identifier"] != expected_id or binary["architecture"] != "arm64"
            or binary["signature"] != "ad-hoc"):
        raise ValueError(f"Unexpected binary identity for {basename}")
    names = set(manifest["files"]) | {"manifest.json", "SHA256SUMS"}
    for name in sorted(names):
        if Path(name).is_absolute() or ".." in Path(name).parts:
            raise ValueError("Invalid component inventory path")
        original = contents / "Helpers" / basename if from_app and name == f"bin/{basename}" else resources / name
        target = dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        if original.is_symlink():
            raise ValueError("Unexpected package symlink")
        shutil.copy2(original, target)
    if basename == "mac-acc-provider":
        return G0["validate_package"](dest, manifest_pins={G0["CANDIDATE2_VERSION"]: pin},
                                      helper_sha=binary_pin or G0["CANDIDATE2_HELPER_SHA"])
    if (manifest["preview_revision"] != "hover-preview-1"
        or manifest["preview_only"] is not True or manifest["lock_allowed"] is not False
        or manifest["cg_identity_proven"] is not False or manifest["redistribution"] != "uipilot_internal_only"
        or manifest["files"].get("contract/response.schema.json") != "9dcf0daf986a01c18583741234495bfc417a7c1d137230f9b6a96adb9ade51ed"
        or manifest["binary"]["identifier"] != "dev.macacc.hover-preview"
        or manifest["binary"]["sha256"] != (binary_pin or FINDER_BINARY_PIN)
        or manifest["files"][f"bin/{basename}"] != (binary_pin or FINDER_BINARY_PIN)
        or set(manifest["files"]) != set(manifest["file_sizes"])):
        raise ValueError("Unexpected Finder preview contract")
    for name, digest in manifest["files"].items():
        target = dest / name
        if target.stat().st_size != manifest["file_sizes"][name] or sha(target) != digest:
            raise ValueError(f"Finder preview inventory mismatch: {name}")
    G0["verify_checksums"](dest / "SHA256SUMS", manifest["files"] | {"manifest.json": pin})
    return manifest


def embed(app, package, basename, resource, manifest, env):
    identifier = manifest["binary"]["identifier"]
    upstream_bin = package / "bin" / basename
    upstream_sha = manifest["binary"]["sha256"]
    target = app / "Contents/Helpers" / basename
    target.parent.mkdir(exist_ok=True)
    shutil.copy2(upstream_bin, target)
    if sha(target) != upstream_sha:
        raise ValueError(f"Changed helper before signing: {basename}")
    shutil.copytree(package, app / "Contents/Resources" / resource, ignore=shutil.ignore_patterns("bin"))
    run(["codesign", "--force", "--sign", "-", "--identifier", identifier, "--timestamp=none", target], env=env)
    digest = sha(target)
    if digest != upstream_sha:
        raise ValueError(f"Embedded {basename} hash differs from the host pin")
    attrs = G0["signing"](target, env)
    if attrs["signature"] != "adhoc" or attrs["identifier"] != identifier or attrs["entitlements"]:
        raise ValueError(f"Unexpected {basename} signature")
    return {"upstream_sha256": upstream_sha, "embedded_sha256": digest, "signing": attrs}


def build(source, from_app, preview_source, output, app_version=None, cef_archive=None, cmake=None, source_receipt=None):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("Build on an Apple Silicon Mac")
    if bool(cef_archive) != bool(cmake) or (cef_archive and not is_development_version(app_version)):
        raise ValueError("The local plugin runtime requires a dev version, pinned CEF archive and CMake")
    if output.exists() or output.is_symlink():
        raise ValueError("Use a new delivery path")
    initial_status = run(["git", "status", "--porcelain"])
    if initial_status and not is_development_version(app_version):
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
    provider_pin, finder_pin = PIN, FINDER_PIN
    provider_binary, finder_binary = G0["CANDIDATE2_HELPER_SHA"], FINDER_BINARY_PIN
    env.pop("UIPILOT_LOCAL_SCREENSHOT_PINS", None)
    if source_receipt:
        top = source.parent.parent / "manifest.json"
        if from_app or preview_source != source.parent / "hover-preview" or sha(top) != source_receipt:
            raise ValueError("Local source build receipt mismatch")
        receipt = json.loads(top.read_bytes())
        provider = receipt["components"]["screenshot/provider"]
        preview = receipt["components"]["screenshot/hover-preview"]
        provider_pin, provider_binary = provider["manifest_sha256"], provider["binary_sha256"]
        finder_pin, finder_binary = preview["manifest_sha256"], preview["binary_sha256"]
        env["UIPILOT_LOCAL_SCREENSHOT_PINS"] = ",".join([provider_pin, provider_binary, finder_binary])
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="uipilot-screenshot-", dir=output.parent) as directory:
        temp = Path(directory)
        provider = temp / "provider"
        preview = temp / "hover-preview"
        manifest = stage_package(source, from_app, provider, "mac-acc-provider", "mac-acc-provider", provider_pin, provider_binary)
        finder = stage_package(preview_source, from_app and preview_source == source, preview,
                               "mac-acc-hover-preview", "hover-preview", finder_pin, finder_binary)
        run(["codesign", "--verify", "--strict", provider / "bin/mac-acc-provider"], env=env)
        run(["codesign", "--verify", "--strict", preview / "bin/mac-acc-hover-preview"], env=env)
        env["UIPILOT_G0_PROVIDER_PACKAGE"] = str(provider)
        plugin_feature = "macos-plugin-local-qa" if cef_archive else "macos-plugin-runtime-acceptance"
        command = [
            "npm", "run", "tauri", "--", "build", "--target", "aarch64-apple-darwin",
            "--features", f"macos-screenshot-elements,macos-find-preview,macos-login-item-preview,{plugin_feature}",
            "--bundles", "app", "--config", "src-tauri/tauri.macos-screenshot.conf.json",
            "--config", "src-tauri/tauri.macos-find-documents.conf.json",
        ]
        if app_version:
            command.extend(["--config", json.dumps({"version": app_version}, separators=(",", ":"))])
        print("Building UiPilot macOS launcher with screenshot element selection", flush=True)
        subprocess.run(command, cwd=ROOT, env=env, check=True)

        stage = temp / "delivery"
        stage.mkdir()
        app = stage / app_name
        run(["ditto", built_app, app], env=env)
        helper = embed(app, provider, "mac-acc-provider", "mac-acc-provider", manifest, env)
        preview_helper = embed(app, preview, "mac-acc-hover-preview", "hover-preview", finder, env)
        run(["codesign", "--force", "--sign", "-", "--timestamp=none", "--entitlements",
             ROOT / "src-tauri/FindDocuments.entitlements", app], env=env)
        run(["codesign", "--verify", "--deep", "--strict", app], env=env)
        print(run(["node", "scripts/verify-macos-bundle.mjs", "--documents",
                   *(["--app-version", app_version] if app_version else []), app], env=env))
        if cef_archive:
            runtime_stage = temp / "runtime"
            runtime_stage.mkdir()
            print("正在构建插件 XPC 服务、执行引擎和面板呈现器", flush=True)
            subprocess.run([sys.executable, ROOT / "scripts/stage-macos-plugin-local-qa.py",
                            app, runtime_stage / app_name, "--cef-archive", cef_archive, "--cmake", cmake],
                           cwd=ROOT, env=env, check=True)
            app = runtime_stage / app_name
            if (sha(app / "Contents/Helpers/mac-acc-provider") != helper["embedded_sha256"]
                or sha(app / "Contents/Helpers/mac-acc-hover-preview") != preview_helper["embedded_sha256"]):
                raise ValueError("Screenshot helper changed during plugin runtime assembly")
            stage = runtime_stage
        if run(["git", "rev-parse", "HEAD"]) != commit or run(["git", "status", "--porcelain"]) != initial_status:
            raise ValueError("Source changed during the build")

        inventory, app_bytes, app_digest = app_receipt(app, sha)
        fixture = stage / "macos-screenshot-browser-button.html"
        shutil.copy2(ROOT / "docs/testing/fixtures" / fixture.name, fixture)
        delivery = {
            "offline_browser_fixture": {"path": fixture.name, "sha256": sha(fixture)},
            "app": str(output / app_name), "source_commit": commit, "source_dirty": bool(initial_status),
            "local_source_build_manifest_sha256": source_receipt, "provider_manifest_sha256": provider_pin, "upstream_helper_sha256": helper["upstream_sha256"],
            "embedded_helper_sha256": helper["embedded_sha256"], "helper_signing": helper["signing"],
            "finder_preview_manifest_sha256": finder_pin, "finder_preview_helper": preview_helper,
            "host_signing": G0["signing"](app, env), "validation_stage": "g0_pending",
            "redistribution": "uipilot_internal_only", "files": inventory,
            "app_size_bytes": app_bytes, "app_inventory_sha256": app_digest,
        }
        record = stage / "delivery.json"
        record.write_text(json.dumps(delivery, ensure_ascii=False, indent=2) + "\n")
        (stage / "delivery.sha256").write_text(f"{sha(record)}  delivery.json\n")
        stage.rename(output)
    print(APP_SUMMARY_PREFIX + format_app_receipt(app_bytes, app_digest))
    print(f"Built and verified {output / app_name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--provider", type=Path, help="reviewed candidate-2 Provider package")
    source.add_argument("--reviewed-g0-app", type=Path, help="existing G0 app containing the exact reviewed package")
    parser.add_argument("--hover-preview", type=Path, help="reviewed Finder preview package when building from Provider directories")
    parser.add_argument("--output", type=Path, required=True, help="new delivery directory")
    parser.add_argument("--app-version", help="version for this application bundle")
    parser.add_argument("--source-receipt", help="SHA-256 returned by the local mac_acc build")
    parser.add_argument("--cef-archive", type=Path)
    parser.add_argument("--cmake", type=Path)
    args = parser.parse_args()
    if args.provider and not args.hover_preview:
        parser.error("--provider requires --hover-preview")
    try:
        source = (args.provider or args.reviewed_g0_app).resolve(strict=True)
        preview = args.hover_preview.resolve(strict=True) if args.hover_preview else source
        build(source, args.reviewed_g0_app is not None, preview, args.output.expanduser().absolute(), args.app_version, args.cef_archive, args.cmake, args.source_receipt)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n{getattr(error, 'output', '') or ''}")
