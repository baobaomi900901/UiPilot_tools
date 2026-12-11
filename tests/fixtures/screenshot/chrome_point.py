"""Run the opt-in Windows Chrome screenshot regression using a compiled Rust lib test exe.

Usage: python chrome_point.py PATH_TO_LIB_TEST_EXE PATH_TO_PROVIDER_EXE
"""

import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import tkinter


user = ctypes.windll.user32
enum_proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
user.WindowFromPoint.argtypes = [wintypes.POINT]
user.WindowFromPoint.restype = wintypes.HWND
TEST_NAME = "screenshot::probe::tests::chrome_points_behind_frozen_overlay"


def window_class(hwnd):
    buffer = ctypes.create_unicode_buffer(256)
    user.GetClassNameW(hwnd, buffer, len(buffer))
    return buffer.value


def process_id(hwnd):
    pid = wintypes.DWORD()
    user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return pid.value


def chrome_windows(pid):
    roots = []
    children = []
    user.EnumWindows(enum_proc(lambda hwnd, _: roots.append(hwnd) or True), 0)
    for root in roots:
        if (process_id(root) == pid and user.IsWindowVisible(root)
                and window_class(root).startswith("Chrome_WidgetWin_")):
            title = ctypes.create_unicode_buffer(256)
            user.GetWindowTextW(root, title, len(title))
            if "UiPilot fixture ready" not in title.value:
                continue
            user.EnumChildWindows(root, enum_proc(lambda hwnd, _: children.append(hwnd) or True), 0)
            for child in children:
                if user.IsWindowVisible(child) and window_class(child) == "Chrome_RenderWidgetHostHWND":
                    return root, child
    return None


def toolbar_targets(root, viewport):
    # Read expected bounds before the overlay is displayed, independently of MSAA.
    script = r"""
Add-Type -AssemblyName UIAutomationClient,WindowsBase
Add-Type 'using System; using System.Runtime.InteropServices; public class Dpi { [DllImport("user32")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context); }'
[void][Dpi]::SetThreadDpiAwarenessContext(-4)
$samples = $env:UIPILOT_TOOLBAR_SAMPLES | ConvertFrom-Json
$window = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$samples.root)
foreach ($s in $samples.points) {
    $point = [System.Windows.Point]::new($s.x, $s.y)
    $el = [System.Windows.Automation.AutomationElement]::FromPoint($point)
    if ($el.Current.ProcessId -ne $window.Current.ProcessId -or
        $el.Current.ControlType.ProgrammaticName -ne "ControlType.$($s.role)") {
        throw "Unexpected toolbar target at $point ($($el.Current.ControlType.ProgrammaticName))"
    }
    $r = $el.Current.BoundingRectangle
    @{role=$s.role; bounds=@($r.X,$r.Y,$r.Width,$r.Height)} | ConvertTo-Json -Compress
}
"""
    samples = {"root": root, "points": [
        {"x": viewport.left + 92, "y": viewport.top - 22, "role": "Button"},
        {"x": viewport.left + 300, "y": viewport.top - 22, "role": "Edit"},
    ]}
    result = subprocess.check_output(
        ["powershell.exe", "-NoProfile", "-Command", "$ErrorActionPreference='Stop'\n" + script],
        env=dict(os.environ, UIPILOT_TOOLBAR_SAMPLES=json.dumps(samples)),
        creationflags=subprocess.CREATE_NO_WINDOW, text=True)
    return [dict(role=t["role"], bounds=list(map(int, t["bounds"])))
            for t in map(json.loads, result.splitlines())]


def verify(browser, test_exe, provider):
    deadline = time.monotonic() + 12
    while not (windows := chrome_windows(browser.pid)):
        if time.monotonic() >= deadline:
            raise RuntimeError("Chrome fixture did not open")
        time.sleep(0.05)
    root, renderer = windows
    # Keep this disposable window above unrelated applications while reading
    # reference bounds. The topmost screenshot fixture is placed above it next.
    user.SetWindowPos(root, -1, 0, 0, 0, 0, 0x13)
    viewport = wintypes.RECT()
    user.GetWindowRect(renderer, ctypes.byref(viewport))
    targets = [
        {"role": "button", "bounds": [viewport.left + 80, viewport.top + 100, 240, 60]},
        {"role": "link", "bounds": [viewport.left + 80, viewport.top + 200, 240, 60]},
        {"role": "conversation row", "bounds": [viewport.left + 80, viewport.top + 300, 240, 60],
         "point": [viewport.left + 96, viewport.top + 325]},
        {"role": "row action", "bounds": [viewport.left + 264, viewport.top + 310, 40, 40]},
    ]
    targets += toolbar_targets(root, viewport)
    frame = wintypes.RECT()
    user.GetWindowRect(root, ctypes.byref(frame))
    overlay = tkinter.Tk()
    try:
        overlay.overrideredirect(True)
        overlay.attributes("-topmost", True)
        overlay.geometry(f"{frame.right-frame.left}x{frame.bottom-frame.top}{frame.left:+}{frame.top:+}")
        overlay.update()
        overlay_hwnd = user.GetAncestor(overlay.winfo_id(), 2)  # GA_ROOT
        for target in targets:
            x, y, w, h = target["bounds"]
            hit = user.WindowFromPoint(wintypes.POINT(*target.get("point", (x + w // 2, y + h // 2))))
            assert user.GetAncestor(hit, 2) == overlay_hwnd, "test overlay must cover the target"
        env = dict(os.environ, UIPILOT_CHROME_POINT_FIXTURE=json.dumps({
            "root": root, "overlay": overlay_hwnd, "targets": targets,
        }), UIPILOT_SCREENSHOT_PROVIDER_EXE=str(provider))
        with subprocess.Popen([test_exe, "--exact", TEST_NAME,
                               "--ignored", "--nocapture"], env=env) as test:
            deadline = time.monotonic() + 25
            while test.poll() is None:
                if time.monotonic() >= deadline:
                    test.kill()
                    raise RuntimeError("Chrome point regression timed out")
                overlay.update()
                time.sleep(0.01)
            return test.returncode
    finally:
        overlay.destroy()
        user.PostMessageW(root, 0x10, 0, 0)  # WM_CLOSE, fixture window only


def main(test_exe, provider):
    listed = subprocess.check_output([test_exe, "--exact", TEST_NAME, "--list"], text=True)
    if TEST_NAME + ": test" not in listed.splitlines():
        raise RuntimeError("Rust test executable does not contain the Chrome point regression")
    user.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    chrome = Path(os.environ["PROGRAMFILES"]) / "Google/Chrome/Application/chrome.exe"
    with tempfile.TemporaryDirectory(prefix="uipilot-chrome-point-", ignore_cleanup_errors=True) as temp:
        page = Path(temp) / "fixture.html"
        page.write_text("""
            <style>.target { position:fixed; z-index:2; left:80px; width:240px; height:60px;
                    box-sizing:border-box; text-align:center; line-height:60px; }</style>
            <button class=target style="top:100px">Fixture button</button>
            <a class=target style="top:200px" href="#target">Fixture link</a>
            <div role="list"><div role="listitem" class="target" style="top:300px">
              <div role="group" aria-label="Conversation" style="height:100%;background:white">
                Row title
                <button style="position:absolute;left:184px;top:10px;width:40px;height:40px">...</button>
              </div>
            </div></div>
            <div role="group" aria-label="Transparent gutter"
                 style="position:fixed;z-index:3;left:80px;top:300px;width:22px;height:60px"></div>
            <div role="group" aria-label="Dense controls" style="height:280px;overflow:hidden">
            """ + "<button>Other</button>" * 2200 + """</div>
            <script>requestAnimationFrame(() => requestAnimationFrame(() => {
                document.title = "UiPilot fixture ready";
            }));</script>""", encoding="utf-8")
        with subprocess.Popen([chrome, "--user-data-dir=" + str(Path(temp) / "profile"),
                               "--no-first-run", "--no-default-browser-check", "--disable-sync",
                               "--disable-background-networking", "--force-device-scale-factor=1",
                               "--window-size=850,650", "--window-position=60,60", "--new-window", page.as_uri()],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as browser:
            try:
                return verify(browser, test_exe, provider)
            finally:
                try:
                    browser.wait(4)
                except subprocess.TimeoutExpired:
                    browser.terminate()


if __name__ == "__main__":
    sys.exit(main(*(Path(arg).resolve(strict=True) for arg in sys.argv[1:])))
