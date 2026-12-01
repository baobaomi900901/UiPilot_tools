"""Assemble a new fixed-path developer App using exact-code XPC peers."""
from pathlib import Path
import argparse
import base64
import ctypes
import hashlib
import importlib.util
import json
import os
import plistlib
import subprocess
import shutil
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "src-tauri/macos-plugin-runtime"
HOST_ID = "com.uipilot.launcher.local-qa"
SERVICE_ID = HOST_ID + ".plugin-runtime"


def run(*args):
    return subprocess.check_output(args, text=True)


def renderer(app, work, archive, cmake):
    spec = importlib.util.spec_from_file_location("renderer_stage", ROOT / "scripts/stage-macos-plugin-renderer.py")
    tools = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tools)
    pinned = work / "cef.tar.bz2"
    shutil.copyfile(archive.resolve(strict=True), pinned)
    with pinned.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != tools.POLICY["sha256"]:
            raise ValueError("Unexpected CEF archive")
    unpack = work / "cef"
    unpack.mkdir()
    subprocess.run(["tar", "-xjf", pinned, "-C", unpack], check=True)
    distribution, = unpack.glob("cef_binary_*")
    wrapper_build = work / "cef-wrapper"
    run(cmake, "-S", distribution, "-B", wrapper_build, "-G", "Unix Makefiles",
        "-DCMAKE_BUILD_TYPE=Release", "-DUSE_SANDBOX=ON")
    run(cmake, "--build", wrapper_build, "--target", "libcef_dll_wrapper", "-j", "6")
    wrapper = wrapper_build / "libcef_dll_wrapper/libcef_dll_wrapper.a"
    sys.path.insert(0, str(ROOT / "spikes/macos-media-probe/cef"))
    from templates_material import generate
    generate(work, app / "Contents/Resources/UiPilotTemplatesAcceptance.bin")
    fixture = (ROOT / "spikes/macos-media-probe/cef/concurrent.html").read_bytes()
    url = "data:text/html;base64," + base64.b64encode(fixture).decode("ascii")
    (work / "media-url.inc").write_text('static constexpr char kMediaUrl[]="' + url + '";\n')
    component = app / "Contents/Helpers" / (tools.POLICY["name"] + ".app")
    binary = tools.manifest(component, tools.POLICY["name"], tools.POLICY["id"])
    identity = work / "renderer-identity.o"
    run("xcrun", "clang", "-arch", "arm64", "-fobjc-arc", "-fblocks", "-mmacosx-version-min=15.7.4",
        "-DUIPILOT_RUNTIME_LOCAL_QA", "-c", NATIVE / "identity.m", "-o", identity)
    cxx = ["xcrun", "clang++", "-arch", "arm64", "-std=c++20", "-mmacosx-version-min=15.7.4",
           "-DCEF_API_VERSION=CEF_API_VERSION_LAST", "-DCEF_USE_SANDBOX", "-fno-rtti",
           "-I", distribution, "-I", work, "-DUIPILOT_SIGNED_TEMPLATES", "-DUIPILOT_CEF_SDK",
           "-DUIPILOT_CEF_ASSETS", "-DUIPILOT_RUNTIME_LOCAL_QA"]
    run(*cxx, tools.COMPONENT / "browser.mm", identity, wrapper, "-framework", "Cocoa", "-framework", "Security", "-o", binary)
    child = work / "cef-child"
    run(*cxx, ROOT / "spikes/macos-media-probe/cef/helper.cc", wrapper, "-framework", "Cocoa", "-o", child)
    frameworks = component / "Contents/Frameworks"
    framework = frameworks / (tools.FRAMEWORK + ".framework")
    version = framework / "Versions/A"
    version.parent.mkdir(parents=True)
    run("ditto", distribution / "Release" / framework.name, version)
    for entry in (tools.FRAMEWORK, "Libraries", "Resources"):
        (framework / entry).symlink_to(Path("Versions/A") / entry)
    (framework / "Versions/Current").symlink_to("A")
    for library in tools.POLICY["libraries"]:
        tools.sign(version / "Libraries" / library, "-", library, {}, work)
    tools.sign(framework, "-", tools.POLICY["frameworkId"], {}, work)
    for suffix, identifier, profile in tools.POLICY["helpers"]:
        name = tools.POLICY["name"] + " Helper" + suffix
        role_id = tools.POLICY["id"] + ".helper" + identifier
        target = tools.manifest(frameworks / (name + ".app"), name, role_id)
        shutil.copyfile(child, target)
        target.chmod(0o755)
        tools.sign(target.parents[2], "-", role_id,
                   {tools.JIT: True} if profile == "jit" else {}, work)
    tools.sign(component, "-", tools.POLICY["id"], {}, work)


def stage(source, destination, cef_archive=None, cmake=None):
    source = source.resolve(strict=True)
    destination = destination.parent.resolve(strict=True) / destination.name
    if destination.suffix != ".app" or os.path.lexists(destination) or source in destination.parents:
        raise ValueError("Choose a new .app destination")
    info = plistlib.loads((source / "Contents/Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != "com.uipilot.launcher" or info.get("CFBundleExecutable") != "UiPilot_tools":
        raise ValueError("Expected the UiPilot host bundle")
    executable = source / "Contents/MacOS/UiPilot_tools"
    symbols = run("nm", "-gU", executable)
    if " _uipilot_runtime_local_qa_host_preflight\n" not in symbols:
        raise ValueError("Build the host with --features macos-plugin-local-qa first")
    run("codesign", "--verify", "--deep", "--strict", source)
    entitlements = run("codesign", "--display", "--entitlements", "-", "--xml", source)
    host_entitlements = plistlib.loads(entitlements.encode()) if entitlements.strip() else {}
    bookmark = "com.apple.security.files.bookmarks.app-scope"
    if host_entitlements and (set(host_entitlements) != {bookmark} or host_entitlements[bookmark] is not True):
        raise ValueError("Unexpected host entitlements")

    manifest = NATIVE / "engine/Cargo.toml"
    metadata = json.loads(run("cargo", "metadata", "--offline", "--locked", "--manifest-path", manifest, "--format-version=1", "--no-deps"))
    subprocess.run(["cargo", "build", "--offline", "--locked", "--release", "--manifest-path", manifest,
                    "--target", "aarch64-apple-darwin"], check=True)
    engine = Path(metadata["target_directory"]) / "aarch64-apple-darwin/release/libuipilot_macos_plugin_service.a"
    with tempfile.TemporaryDirectory(prefix=".uipilot-local-runtime-", dir=destination.parent) as temporary:
        work = Path(temporary)
        app = work / "UiPilot.app"
        subprocess.run(["ditto", source, app], check=True)
        local_info = dict(info, CFBundleIdentifier=HOST_ID, UiPilotLocalPluginQA=True)
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps(local_info))
        service = app / "Contents/XPCServices/PluginRuntime.xpc"
        if os.path.lexists(service):
            raise ValueError("The source host already contains an XPC service")
        binary = service / "Contents/MacOS/PluginRuntime"
        binary.parent.mkdir(parents=True)
        service_info = plistlib.loads((NATIVE / "Service-Info.plist").read_bytes())
        service_info["CFBundleIdentifier"] = SERVICE_ID
        (service / "Contents/Info.plist").write_bytes(plistlib.dumps(service_info))
        worker = binary.parent / "PluginEngine"
        subprocess.run(["xcrun", "clang", "-arch", "arm64", "-mmacosx-version-min=15.7.4",
                        "-Wall", "-Wextra", "-Werror", "-DUIPILOT_ENGINE_WORKER_MAIN", "-DUIPILOT_SANDBOX_SMOKE",
                        NATIVE / "local_worker.c", NATIVE / "sandbox_smoke.c", engine,
                        "-framework", "Foundation", "-framework", "Security", "-o", worker], check=True)
        worker_entitlements = work / "worker.entitlements"
        worker_entitlements.write_bytes(plistlib.dumps({
            "com.apple.security.app-sandbox": True,
            "com.apple.security.inherit": True,
        }))
        subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", "com.uipilot.launcher.plugin-engine",
                        "--entitlements", worker_entitlements, worker], check=True)
        subprocess.run(["xcrun", "clang", "-arch", "arm64", "-mmacosx-version-min=15.7.4",
                        "-fobjc-arc", "-fblocks", "-Wall", "-Wextra", "-Werror",
                        "-DUIPILOT_RUNTIME_LOCAL_QA", "-DUIPILOT_SANDBOX_SMOKE",
                        NATIVE / "identity.m", NATIVE / "service.m", NATIVE / "local_worker.c", NATIVE / "sandbox_smoke.c", engine,
                        "-framework", "Foundation", "-framework", "Security", "-o", binary], check=True)
        service_entitlements = work / "service.entitlements"
        service_entitlements.write_bytes(plistlib.dumps({
            "com.apple.security.app-sandbox": True,
            "com.apple.security.temporary-exception.files.absolute-path.read-only": [str(destination) + "/"],
        }))
        subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", SERVICE_ID, "--entitlements", service_entitlements, service], check=True)
        if cef_archive is not None:
            renderer(app, work, cef_archive, cmake.resolve(strict=True))
        host_profile = work / "host.entitlements"
        host_profile.write_bytes(plistlib.dumps(host_entitlements))
        subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", HOST_ID, "--entitlements", host_profile, app], check=True)
        run("codesign", "--verify", "--deep", "--strict", app)
        # Publish exclusively. The profile names this final path and never a parent directory.
        libc = ctypes.CDLL(None, use_errno=True)
        rename = libc.renamex_np
        rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
        if rename(os.fsencode(app), os.fsencode(destination), 0x00000004):
            error = ctypes.get_errno()
            raise OSError(error, os.strerror(error), destination)
    print(run(destination / "Contents/MacOS/UiPilot_tools", "--plugin-runtime-local-qa-preflight"), end="")
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--cef-archive", type=Path)
    parser.add_argument("--cmake", type=Path)
    arguments = parser.parse_args()
    if bool(arguments.cef_archive) != bool(arguments.cmake):
        parser.error("Pass both --cef-archive and --cmake")
    stage(arguments.source, arguments.destination, arguments.cef_archive, arguments.cmake)
