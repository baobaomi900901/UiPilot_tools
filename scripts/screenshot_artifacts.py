"""Read and verify the platform component shipped in the tools checkout."""
from contextlib import contextmanager
from pathlib import Path
import shutil
import tempfile
import zipfile

from package import hash_file, read_json


@contextmanager
def unpack_component(root, component):
    lock = read_json(root / "third-party/screenshot-components.lock.json")
    spec = lock[component]
    archive = root / "third-party/screenshot-components" / spec["asset"]
    if not archive.is_file():
        raise ValueError(f"仓库内缺少截图组件：{archive}")
    with tempfile.TemporaryDirectory() as temporary:
        # Keep verification and extraction bound to the same bytes if a checkout changes.
        snapshot = Path(temporary) / "input.zip"
        shutil.copyfile(archive, snapshot)
        if hash_file(snapshot) != spec["sha256"]:
            raise ValueError(f"{component} 归档 SHA-256 不匹配：{archive}")
        directory = Path(temporary) / "package"
        with zipfile.ZipFile(snapshot) as bundle:
            bundle.extractall(directory)
        for relative, expected in spec["files"].items():
            path = directory / relative
            if not path.is_file() or hash_file(path) != expected:
                raise ValueError(f"{component} 文件校验失败：{relative}")
            if component == "mac_acc" and path.parent.name == "bin":
                path.chmod(0o755)
        print(f"已校验 {component} {spec['version']}", flush=True)
        yield directory, spec
