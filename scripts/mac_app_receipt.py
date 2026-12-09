"""Inventory a staged macOS App before exposing its delivery path."""
import hashlib
import json
import os


APP_SUMMARY_PREFIX = "UIPILOT_MAC_APP_SUMMARY "


def app_receipt(app, hash_file):
    if not app.is_dir() or app.is_symlink():
        raise ValueError(f"无效 Mac App 目录：{app}")
    digest = hashlib.sha256()
    inventory = {}
    size = 0
    for path in sorted(app.rglob("*")):
        relative = path.relative_to(app).as_posix()
        if path.is_symlink():
            record = (relative, "link", os.readlink(path))
            if path.is_file():
                inventory[relative] = hash_file(path)
        elif path.is_file():
            length = path.stat().st_size
            checksum = hash_file(path)
            inventory[relative] = checksum
            size += length
            record = (relative, "file", length, checksum)
        else:
            continue
        digest.update((json.dumps(record) + "\n").encode("utf-8"))
    return inventory, size, digest.hexdigest()


def format_app_receipt(size, digest):
    return f"App 文件共 {size:,} 字节 · 文件清单 SHA256 {digest}"
