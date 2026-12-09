"""Download pinned private Release assets; keep only verified archives in the build cache."""
from contextlib import contextmanager
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import zipfile

from package import hash_file, read_json


@contextmanager
def unpack_component(root, component):
    lock = read_json(root / "third-party/screenshot-components.lock.json")
    spec = lock[component]
    cache = root / "artifacts/provider-build/downloads"
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / (spec["sha256"] + ".zip")
    # Each invocation gets its own extraction. The Windows staging directory has
    # a separate lock which also covers its capability probe and replacements.
    from provider_build import locked
    with tempfile.TemporaryDirectory(dir=cache) as temporary:
        work = Path(temporary)
        with locked(archive.with_suffix(".lock")):
            if not archive.is_file() or hash_file(archive) != spec["sha256"]:
                if not shutil.which("gh"):
                    raise ValueError("请安装 GitHub CLI (gh)，并使用有私有制品读取权限的账号登录")
                download = work / "download.zip"
                repository = lock["repository"]
                print(f"下载 {component} {spec['version']}（{repository}）", flush=True)
                result = subprocess.run(["gh", "release", "download", lock["release"],
                                         "--repo", "github.com/" + repository, "--pattern", spec["asset"],
                                         "--output", str(download)])
                if result.returncode:
                    raise ValueError(f"下载 {component} 失败。请检查网络、gh 登录及 {repository} 的读取权限")
                if hash_file(download) != spec["sha256"]:
                    raise ValueError(f"{component} 下载包 SHA-256 不匹配")
                os.replace(download, archive)
            directory = work / "package"
            with zipfile.ZipFile(archive) as bundle:
                bundle.extractall(directory)
        for relative, expected in spec["files"].items():
            path = directory / relative
            if not path.is_file() or hash_file(path) != expected:
                raise ValueError(f"{component} 文件校验失败：{relative}")
            if component == "mac_acc" and path.parent.name == "bin":
                path.chmod(0o755)
        print(f"已校验 {component} {spec['version']}", flush=True)
        yield directory, spec
