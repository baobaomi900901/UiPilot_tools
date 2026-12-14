"""Assemble and independently check a production Apple Silicon update and its installer."""
import hashlib
import json
import mmap
import os
from pathlib import Path, PurePosixPath
import plistlib
import re
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
from typing import NamedTuple

from mac_app_receipt import app_receipt
from screenshot_artifacts import unpack_component
import package

UNPACKED_LIMIT = 2 * 1024**3
ENTRY_LIMIT = 50_000
APP = "UiPilot.app"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def external(*command, env=None, stderr=False, timeout=None):
    # Child errors may include credential metadata. Report the failed stage only.
    context = os.environ if env is None else env
    clean = {k: v for k, v in context.items() if k.upper() not in package.RELEASE_SECRETS}
    try:
        result = subprocess.run(command, capture_output=True, env=clean, timeout=timeout)
    except subprocess.TimeoutExpired:
        raise ValueError("Mac 发布检查超时") from None
    require(not result.returncode, f"Mac 发布检查失败，请核对 {Path(command[0]).name} {command[1]}")
    return (result.stderr if stderr else result.stdout).decode("utf-8", errors="replace").strip()


def signing_identity():
    identity = os.getenv("UIPILOT_MAC_SIGN_IDENTITY", "").upper().strip()
    require(re.fullmatch(r"[0-9A-F]{40}", identity), "请配置 Developer ID Application 证书 SHA-1")
    available = external("/usr/bin/security", "find-identity", "-p", "codesigning", "-v")
    found = re.search(rf'^\s*\d+\) {identity} "Developer ID Application: .+ \(([A-Z0-9]{{10}})\)"',
                      available, re.MULTILINE)
    require(found, "未找到有效的 Developer ID Application 签名身份")
    return identity, found.group(1)


def notarize(target, submission, profile):
    response = external("/usr/bin/xcrun", "notarytool", "submit", submission,
                        "--keychain-profile", profile, "--wait", "--output-format", "json")
    require(json.loads(response).get("status") == "Accepted", "Apple 尚未通过公证，请核对公证记录")
    external("/usr/bin/xcrun", "stapler", "staple", target)


def adhoc_marker(exe):
    reader = runpy.run_path(str(Path(__file__).with_name("stage-macos-plugin-renderer.py")))["build_marker"]
    return reader(exe, b"__uipupd", b"UIPILOT-UPD-AD01")


class ScreenshotHelper(NamedTuple):
    directory: Path
    name: str
    resource: str
    manifest: dict

    @property
    def binary_sha(self):
        return self.manifest["binary"]["sha256"]


def stage_adhoc_helpers(root, work, *, app=None):
    """Use the same reviewed inventory for assembly and for inspecting either final artifact."""
    stage = runpy.run_path(str(root / "scripts/build-macos-screenshot-elements.py"))["stage_package"]
    helpers = []
    with unpack_component(root, "mac_acc") as (source, spec):
        components = package.read_json(source / "manifest.json")["components"]
        for part, name, resource in (("provider", "mac-acc-provider", "mac-acc-provider"),
                                     ("hover-preview", "mac-acc-hover-preview", "hover-preview")):
            prefix = f"screenshot/{part}"
            pin = spec["files"][f"{prefix}/bin/{name}"]
            if app is not None:
                binary = app / "Contents/Helpers" / name
                require(binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK),
                        f"免证书版缺少可执行截图组件 {name}")
            directory = work / part
            manifest = stage(app if app is not None else source / prefix, app is not None,
                             directory, name, resource, components[prefix]["manifest_sha256"], pin)
            require("THIRD_PARTY_NOTICES.txt" in manifest["files"], f"截图组件未声明第三方许可 {name}")
            if app is None:
                external("/usr/bin/codesign", "--verify", "--strict", directory / "bin" / name)
            helpers.append(ScreenshotHelper(directory, name, resource, manifest))
    return helpers


def verify_adhoc_helpers(root, app, host):
    with tempfile.TemporaryDirectory() as temp:
        for helper in stage_adhoc_helpers(root, Path(temp).resolve(), app=app):
            require(host.find(helper.binary_sha.encode("ascii")) >= 0,
                    f"免证书版主程序未绑定截图组件 {helper.name}")


def verify_app(root, app, version, team, *, adhoc=False):
    config = package.read_json(root / "src-tauri/tauri.conf.json")
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(info.get("CFBundleIdentifier") == config["identifier"]
            and info.get("CFBundlePackageType") == "APPL"
            and info.get("CFBundleExecutable") == config["mainBinaryName"]
            and info.get("CFBundleShortVersionString") == version, "App 标识、版本或入口不一致")
    exe = app / "Contents/MacOS" / config["mainBinaryName"]
    require(external("/usr/bin/lipo", "-archs", exe) == "arm64", "更新仅支持原生 arm64")
    external("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
    signing = external("/usr/bin/codesign", "-dvvv", app, stderr=True).splitlines()
    flags = re.search(r"\bflags=0x([a-f0-9]+)\b", "\n".join(signing), re.IGNORECASE)
    require(flags and int(flags[1], 16) & 0x10000, "主程序未启用 Hardened Runtime")
    if adhoc:
        require(team is None and "Signature=adhoc" in signing and "TeamIdentifier=not set" in signing
                and info.get("UiPilotUpdateProfile") == "adhoc-v1"
                and info.get("CFBundleVersion") == version, "免证书版的签名、标识或版本不匹配")
    else:
        require("UiPilotUpdateProfile" not in info and f"TeamIdentifier={team}" in signing
                and any(line.startswith("Authority=Developer ID Application:") for line in signing),
                "Developer ID Application 或 Team 不匹配")
    # Guard against a stale incremental build compiled without a feed or with another trust root.
    with exe.open("rb") as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as mapped:
        for key in ("UIPILOT_APP_RELEASE_REPO", "UIPILOT_PLUGIN_RELEASE_REPO",
                    "UIPILOT_APP_UPDATE_PUBKEY", "UIPILOT_PLUGIN_UPDATE_PUBKEY"):
            value = os.getenv(key, "").strip().encode()
            require(value and mapped.find(value) >= 0, f"正式宿主缺少预期的 {key}")
        if adhoc:
            require(adhoc_marker(exe), "宿主编译模式不匹配")
            verify_adhoc_helpers(root, app, mapped)
    if not adhoc:
        external("/usr/bin/xcrun", "stapler", "validate", app)
        external("/usr/sbin/spctl", "--assess", "--type", "execute", app)


def inside_link(relative, target):
    if not target or PurePosixPath(target).is_absolute():
        return False
    depth = len(relative.parts) - 2
    for part in PurePosixPath(target).parts:
        depth += -1 if part == ".." else 1
        if depth < 0:
            return False
    return True


def archive_app(app, path):
    require(app.name == APP and app.is_dir() and not app.is_symlink(), "需要唯一的应用包")

    def metadata(entry):
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        return entry

    total = 0
    with tarfile.open(path, "x:gz", format=tarfile.PAX_FORMAT, dereference=False) as archive:
        for index, item in enumerate([app, *sorted(app.rglob("*"))]):
            require(index < ENTRY_LIMIT, "更新包条目过多")
            if item.is_symlink():
                target = item.readlink()
                require(inside_link(item.relative_to(app.parent), str(target))
                        and item.exists() and item.resolve().is_relative_to(app.resolve()),
                        "更新包内存在无效或越界链接")
            elif item.is_file():
                total += item.stat().st_size
                require(total <= UNPACKED_LIMIT and item.stat().st_nlink == 1, "文件过大或出现硬链接")
            else:
                require(item.is_dir(), "更新包含有特殊文件")
            require(not item.lstat().st_mode & 0o6000, "不允许特殊可执行权限")
            archive.add(item, arcname=item.relative_to(app.parent), recursive=False, filter=metadata)


def extract_app(path, scratch):
    """Audit the exact archive, writing regular files before any relative links."""
    app = scratch / APP
    total, seen, links = 0, set(), []
    require(not any(scratch.iterdir()), "解压检查需要空目录")
    with tarfile.open(path, "r:gz") as archive:
        for index, entry in enumerate(archive):
            relative = PurePosixPath(entry.name)
            total += entry.size
            require(index < ENTRY_LIMIT and total <= UNPACKED_LIMIT and entry.size >= 0
                    and relative.parts and relative.parts[0] == APP and ".." not in relative.parts
                    and relative not in seen and not entry.mode & 0o6000, "更新归档异常")
            seen.add(relative)
            dest = scratch / relative
            if entry.isdir():
                dest.mkdir()
            elif entry.isfile():
                with archive.extractfile(entry) as src, dest.open("xb") as out:
                    shutil.copyfileobj(src, out)
                dest.chmod(entry.mode & 0o777)
            elif entry.issym():
                require(inside_link(relative, entry.linkname), "不允许绝对或越界链接")
                links.append((dest, entry.linkname))
            else:
                raise ValueError("更新归档不允许硬链接或特殊文件")
    for dest, target in links:
        require(dest.parent.resolve() == dest.parent, "更新归档链接父级异常")
        dest.symlink_to(target)
    for dest, _ in links:
        require(dest.resolve(strict=True).is_relative_to(app), "更新归档链接越界")
    require(app.is_dir() and not app.is_symlink(), "更新归档缺少应用")
    return app


def verify_distribution(root, directory, version, *, adhoc=False):
    identity, team = (None, None) if adhoc else signing_identity()
    archive = directory / f"UiPilot_{version}_aarch64.app.tar.gz"
    image = directory / f"UiPilot_{version}_aarch64.dmg"
    external("/usr/bin/hdiutil", "verify", image)
    if not adhoc:
        external("/usr/bin/codesign", "--verify", "--strict", image)
        with tempfile.TemporaryDirectory() as temp:
            prefix = Path(temp) / "cert"
            external("/usr/bin/codesign", "-d", f"--extract-certificates={prefix}", image)
            require(hashlib.sha1((Path(temp) / "cert0").read_bytes()).hexdigest().upper() == identity,
                    "安装映像签名证书与指定身份不一致")
        external("/usr/bin/xcrun", "stapler", "validate", image)
        external("/usr/sbin/spctl", "--assess", "--type", "open", "--context", "context:primary-signature", image)
    with tempfile.TemporaryDirectory(dir=directory.parent) as temp:
        work = Path(temp).resolve()
        app = extract_app(archive, work)
        verify_app(root, app, version, team, adhoc=adhoc)
        if not adhoc:
            check = runpy.run_path(str(root / "scripts/package-macos-plugin-dmg.py"))["check"]
            cdhash = check(app, identity)
        mount = work / "mounted"
        mount.mkdir()
        external("/usr/bin/hdiutil", "attach", image, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount)
        try:
            if adhoc:
                require((mount / "Applications").readlink() == Path("/Applications"), "安装映像应用目录无效")
                verify_app(root, mount / APP, version, team, adhoc=True)
                require(app_receipt(app, package.hash_file) == app_receipt(mount / APP, package.hash_file),
                        "安装映像与免证书更新包内容不一致")
            else:
                require(check(mount / APP, identity) == cdhash, "安装映像与更新包的应用签名不一致")
        finally:
            external("/usr/bin/hdiutil", "detach", mount)


def build_adhoc_update(root, directory, version):
    """Build the opted-in host only. Same-team XPC/renderer remain unavailable."""
    build = runpy.run_path(str(root / "scripts/build-desktop.py"))
    with tempfile.TemporaryDirectory(dir=directory.parent) as temp:
        work = Path(temp).resolve()
        helpers = stage_adhoc_helpers(root, work)
        source = build["build_mac_host"](None, version, None, display_version=version,
                                         distribution_staging=work, adhoc_helpers=helpers)
        embed = runpy.run_path(str(root / "scripts/build-macos-screenshot-elements.py"))["embed"]
        env = build["without_secrets"]()
        for component in helpers:
            embed(source, *component, env=env)
        files = work / "files"
        files.mkdir()
        app = files / APP
        source.rename(app)
        info = app / "Contents/Info.plist"
        data = plistlib.loads(info.read_bytes())
        data["UiPilotUpdateProfile"] = "adhoc-v1"
        info.write_bytes(plistlib.dumps(data))
        external("/usr/bin/codesign", "--force", "--sign", "-", "--options", "runtime",
                 "--entitlements", root / "src-tauri/FindDocuments.entitlements", app)
        verify_app(root, app, version, None, adhoc=True)
        external("node", root / "scripts/verify-macos-bundle.mjs", "--documents", "--app-version", version, app)
        print("已校验免证书版截图元素识别组件和悬停预览组件", flush=True)
        # Run only the freshly compiled local binary, never a recovered/downloaded artifact.
        external(app / "Contents/MacOS" / data["CFBundleExecutable"], "--adhoc-update-preflight", timeout=30)
        archive = directory / f"UiPilot_{version}_aarch64.app.tar.gz"
        archive_app(app, archive)
        (files / "Applications").symlink_to("/Applications")
        image = directory / f"UiPilot_{version}_aarch64.dmg"
        external("/usr/bin/hdiutil", "create", "-quiet", "-volname", "UiPilot", "-fs", "HFS+",
                 "-format", "UDZO", "-srcfolder", files, image)
        verify_distribution(root, directory, version, adhoc=True)
        return archive


def build_update(root, directory, version):
    identity, team = signing_identity()
    profile = os.getenv("UIPILOT_MAC_NOTARY_PROFILE", "").strip()
    require(profile and not profile.startswith("-"), "请配置 Apple 公证钥匙串 profile 名称")
    settings = root / ".uipilot-local.json"
    local = package.read_json(settings) if settings.is_file() else {}
    cef = os.getenv("UIPILOT_CEF_ARCHIVE") or local.get("macos_cef_archive")
    cmake = os.getenv("UIPILOT_CMAKE") or local.get("macos_cmake") or shutil.which("cmake")
    require(cef and cmake and sys.version_info >= (3, 11), "Mac 正式版需要固定 CEF、CMake 与 Python 3.11+")
    build = runpy.run_path(str(root / "scripts/build-desktop.py"))
    with tempfile.TemporaryDirectory(dir=directory.parent) as temp:
        work = Path(temp).resolve()
        env = build["mac_build_environment"]()
        env["UIPILOT_XPC_SIGN_IDENTITY"] = identity
        env.pop("UIPILOT_XPC_SANDBOX_SMOKE", None)
        source = build["build_mac_host"](None, version, None, display_version=version, distribution_staging=work)
        native = work / "Host.app"
        external("/usr/bin/ditto", source, native)
        external("/usr/bin/codesign", "--force", "--sign", identity, "--options", "runtime", "--timestamp",
                 "--entitlements", root / "src-tauri/FindDocuments.entitlements", native)
        scripts = root / "scripts"
        runtime, app = work / "Runtime.app", work / APP
        print("正在签署并验证 XPC 和 CEF 组件…", flush=True)
        external("/bin/bash", scripts / "stage-macos-plugin-runtime.sh", native, runtime, env=env)
        external(sys.executable, scripts / "stage-macos-plugin-renderer.py", runtime, app,
                 (root / Path(cef).expanduser()).resolve(strict=True),
                 (root / Path(cmake).expanduser()).resolve(strict=True),
                 "--identity", identity, "--installed-documents", env=env)
        print("正在等待 Apple 公证 App…", flush=True)
        submission = work / "application.zip"
        external("/usr/bin/ditto", "-c", "-k", "--keepParent", app, submission)
        notarize(app, submission, profile)
        verify_app(root, app, version, team)
        archive = directory / f"UiPilot_{version}_aarch64.app.tar.gz"
        archive_app(app, archive)
        image = directory / f"UiPilot_{version}_aarch64.dmg"
        external(sys.executable, scripts / "package-macos-plugin-dmg.py", app, image, "--identity", identity)
        print("正在等待 Apple 公证安装映像…", flush=True)
        notarize(image, image, profile)
        verify_distribution(root, directory, version)
        return archive
