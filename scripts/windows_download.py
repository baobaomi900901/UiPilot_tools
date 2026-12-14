"""Resumable GitHub Actions downloads. Only the final GitHub digest authenticates cached bytes."""
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
import hashlib
import os
from pathlib import Path
import tempfile
import threading
import time

import package

CHUNK = 512 * 1024
WORKERS = 4
BACKOFF = (2, 4, 8)
MIB = 1024 * 1024


def atomic_write(path, data):
    stream = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    tmp = Path(stream.name)
    try:
        with stream:
            stream.write(data)
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def fetch(api, cache, asset):
    size = asset["size_in_bytes"]
    digest = asset["digest"].removeprefix("sha256:")
    directory = package.ordinary_directory(cache / f"{asset['id']}-{digest}")
    directory.mkdir(mode=0o700, exist_ok=True)
    parts = [(start, min(start + CHUNK, size), directory / f"{start}.part")
             for start in range(0, size, CHUNK)]
    stopped = threading.Event()

    def receive(start, end, path):
        for attempt in range(len(BACKOFF) + 1):
            if stopped.is_set():
                return
            try:
                data = api(f"actions/artifacts/{asset['id']}/zip", byte_range=(start, end - 1))
                if len(data) != end - start:
                    raise OSError("分段长度不符")
                break
            except OSError:
                if attempt == len(BACKOFF):
                    raise OSError(f"Windows 附件第 {start // CHUNK + 1} 段下载失败，已尝试 {attempt + 1} 次") from None
                delay = BACKOFF[attempt]
                print(f"第 {start // CHUNK + 1} 段下载中断，{delay} 秒后重试（{attempt + 1}/{len(BACKOFF)}）", flush=True)
                stopped.wait(delay)
        atomic_write(path, data)

    missing = []
    done = 0
    for start, end, path in parts:
        if not path.is_symlink() and path.is_file() and path.stat().st_size == end - start:
            done += end - start
        else:
            missing.append((start, end, path))

    def progress():
        print(f"Windows 附件 {done / MIB:.2f} / {size / MIB:.2f} MiB"
              f"（{done * 100 // size}%），已等待 {int(time.monotonic() - began)} 秒", flush=True)

    if done:
        print(f"已保留 {len(parts) - len(missing)} / {len(parts)} 段，合并后核对完整 SHA-256", flush=True)
    began = time.monotonic()
    progress()
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        pending = {pool.submit(receive, *part): part[1] - part[0] for part in missing}
        try:
            while pending:
                completed, _ = wait(pending, timeout=15, return_when=FIRST_COMPLETED)
                for job in completed:
                    job.result()
                    done += pending.pop(job)
                progress()
        finally:
            stopped.set()
            for job in pending:
                job.cancel()

    raw = bytearray()
    for start, end, path in parts:
        if path.is_symlink() or not path.is_file():
            raise ValueError("Windows 附件缓存文件异常")
        with path.open("rb") as stream:
            block = stream.read(end - start + 1)
        if len(block) != end - start:
            raise ValueError("Windows 附件分段长度异常")
        raw.extend(block)
    if hashlib.sha256(raw).hexdigest() != digest:
        for _, _, path in parts:
            path.unlink(missing_ok=True)
        raise ValueError("GitHub 附件摘要不匹配，已清除本次分段，请重试")
    return raw
