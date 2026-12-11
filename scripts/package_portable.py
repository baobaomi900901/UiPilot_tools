"""Assemble a Windows application ZIP within the managed Provider build session."""
from __future__ import annotations

import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import sys
import time
from types import SimpleNamespace
from zipfile import ZIP_DEFLATED, ZipFile

from provider_build import build_session, validate_pe_x64


def resource_paths(base, windows):
    # Tauri applies a JSON merge patch. A Windows array replaces the base array.
    resources = windows.get("bundle", {}).get("resources", base.get("bundle", {}).get("resources"))
    if not isinstance(resources, list) or not resources:
        raise ValueError("Windows bundle must declare a list of resources")
    seen = set()
    for name in resources:
        if not isinstance(name, str) or not re.fullmatch(r"resources/(?:[\w.-]+/)*[\w.-]+", name):
            raise ValueError(f"Unsupported Windows bundle resource: {name!r}")
        path = PurePosixPath(name)
        if any(part in {".", ".."} or part.endswith(".") for part in name.split("/")):
            raise ValueError(f"Unsafe Windows bundle resource: {name}")
        if name.casefold() in seen:
            raise ValueError(f"Duplicate Windows bundle resource: {name}")
        seen.add(name.casefold())
        yield path


def ordinary_file(path, packaging):
    packaging.ordinary_directory(path.parent)
    if not path.is_file() or packaging.is_reparse(path) or not path.stat().st_size:
        raise ValueError(f"Missing, empty or non-ordinary package input: {path}")


def verify_archive(zip_path, entries):
    with ZipFile(zip_path) as archive:
        names = archive.namelist()
        if len(names) != len(entries) or set(names) != entries.keys():
            raise ValueError("Portable archive content mismatch")
        for name, expected in entries.items():
            digest = hashlib.sha256()
            size = 0
            with archive.open(name) as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    size += len(block)
                    digest.update(block)
            if {"size": size, "sha256": digest.hexdigest()} != expected:
                raise ValueError(f"Portable archive hash or size mismatch: {name}")


def assemble(req, artifact, sources, packaging):
    directory = artifact.with_suffix("")
    directory.mkdir()
    files = {}
    for relative, source in sources.items():
        packaging.cancelled(req)
        ordinary_file(source, packaging)
        destination = directory / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        expected = packaging.hash_file(source)
        shutil.copyfile(source, destination)
        if packaging.hash_file(destination) != expected:
            raise ValueError(f"Copied resource hash mismatch: {source}")
        files[relative] = {"size": destination.stat().st_size, "sha256": expected}

    manifest = directory / "manifest.json"
    packaging.write_json(manifest, {
        "schemaVersion": 1,
        "edition": req["edition"],
        "version": req["version"],
        "displayVersion": req["displayVersion"],
        "files": files,
    })
    entries = {
        **files,
        manifest.name: {"size": manifest.stat().st_size, "sha256": packaging.hash_file(manifest)},
    }
    with ZipFile(artifact, "x", compression=ZIP_DEFLATED) as archive:
        for relative in entries:
            packaging.cancelled(req)
            archive.write(directory / relative, f"{directory.name}/{relative}")
    verify_archive(artifact, {f"{directory.name}/{name}": info for name, info in entries.items()})


def archive_name(req):
    return f"{req['productName']}_{req['displayVersion']}_x64.zip"


def build(req, tools, command, packaging):
    node, npm_cli = tools
    root = Path(req["root"])
    tauri = root / "src-tauri"
    directory = Path(req["runDirectory"])
    base = packaging.read_json(tauri / "tauri.conf.json")
    windows = packaging.read_json(tauri / "tauri.windows.conf.json")
    binary = windows.get("mainBinaryName", base.get("mainBinaryName", req["productName"]))
    if not isinstance(binary, str) or not re.fullmatch(r"[A-Za-z0-9_-]+", binary):
        raise ValueError("Invalid Windows binary name")
    candidate = tauri / "target/release" / f"{binary}.exe"
    resources = {path.as_posix(): tauri / path for path in resource_paths(base, windows)}
    artifact = directory / archive_name(req)
    config = directory / "version.json"
    packaging.write_json(config, {"version": req["version"]})

    def step(stage, args):
        packaging.cancelled(req)
        packaging.log(req, f"[{time.strftime('%H:%M:%S')}] {stage}")
        code = command(args, req)
        packaging.cancelled(req)
        if code:
            raise RuntimeError(f"{stage} failed (exit {code}). See run.log.")

    def runner(args, *, cwd, env):
        # The worker is a dedicated process. Its normal child-command path
        # filters conflicting overrides while preserving this session token.
        key = "UIPILOT_PROVIDER_BUILD_SESSION"
        previous = os.environ.get(key)
        os.environ[key] = env[key]
        backup = directory / "previous-host.exe"
        try:
            packaging.ordinary_directory(candidate.parent)
            if os.path.lexists(candidate):
                ordinary_file(candidate, packaging)
                candidate.replace(backup)
            try:
                step("编译免安装主程序", args)
                if not os.path.lexists(candidate):
                    raise ValueError("No fresh Windows executable generated")
                ordinary_file(candidate, packaging)
                validate_pe_x64(candidate)
                for source in resources.values():
                    ordinary_file(source, packaging)
                step("校验免安装包生产资源", [sys.executable, "scripts/provider_build.py", "validate"])
                step("校验 Everything 生产安装助手",
                     [node, npm_cli, "run", "stage:managed-everything:production"])
                packaging.log(req, f"[{time.strftime('%H:%M:%S')}] 组装并校验免安装 ZIP")
                assemble(req, artifact, {candidate.name: candidate, **resources}, packaging)
            except BaseException:
                if backup.exists():
                    backup.replace(candidate)
                raise
            else:
                backup.unlink(missing_ok=True)
            return SimpleNamespace(returncode=0)
        finally:
            if previous is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = previous

    build_session(root, ["build", "--no-bundle", "--config", str(config)], runner=runner)
    return artifact
