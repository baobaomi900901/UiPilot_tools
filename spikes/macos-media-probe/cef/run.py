"""Build and run the fixed OSR probe from the pinned official arm64 minimal archive."""
import argparse
import base64
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import signal
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
SHA256 = 'eb4877f894615c0f1b806b699c74d19c476696f7716daee22811b883a9e8441f'
NAME = 'UiPilotCefProbe'


def info(app, name, identifier):
    macos = app / 'Contents/MacOS'
    macos.mkdir(parents=True)
    (app / 'Contents/Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': identifier, 'CFBundleExecutable': name, 'CFBundlePackageType': 'APPL',
        'CFBundleName': name, 'CFBundleVersion': '1', 'LSBackgroundOnly': True,
    }))
    return macos / name


def assemble(cef, wrapper, root):
    app = root / (NAME+'.app')
    host = info(app, NAME, 'org.uipilot.cef-media-probe')
    folder = app / 'Contents/Frameworks'
    folder.mkdir()
    framework = folder / 'Chromium Embedded Framework.framework'
    subprocess.run(['ditto', cef / 'Release' / framework.name, framework], check=True)
    subprocess.run(['codesign', '--force', '--sign', '-', framework], check=True)
    fixture = base64.b64encode((HERE / 'fixture.html').read_bytes()).decode()
    (root / 'fixture.inc').write_text('static constexpr char kFixture[] = "data:text/html;base64,'+fixture+'";\n')
    common = ['xcrun', 'clang++', '-arch','arm64','-std=c++20','-mmacosx-version-min=13.0',
              '-DCEF_API_VERSION=CEF_API_VERSION_LAST','-DCEF_USE_SANDBOX','-fno-rtti','-I',cef,'-I',root]
    for src, dest in [('host.mm', host), ('helper.cc', root/'Helper')]:
        subprocess.run([*common,HERE/src,wrapper,'-framework','Cocoa','-o',dest],check=True)
    for suffix in ['', ' (Alerts)', ' (GPU)', ' (Plugin)', ' (Renderer)']:
        name = NAME+' Helper'+suffix
        helper = folder / (name+'.app')
        binary = info(helper,name,'org.uipilot.cef-media-probe.helper'+suffix.replace(' (','.').replace(')','').lower())
        shutil.copy2(root/'Helper',binary)
        subprocess.run(['codesign','--force','--sign','-',helper],check=True)
    subprocess.run(['codesign','--force','--sign','-',app],check=True)
    subprocess.run(['codesign','--verify','--deep','--strict',app],check=True)
    return host


def exercise(host, root, diagnostic=False):
    home = root / ('diagnostic-home' if diagnostic else 'strict-home')
    home.mkdir(mode=0o700)
    tmp = home/'tmp'
    tmp.mkdir(mode=0o700)
    proc = subprocess.Popen([host],start_new_session=True,env={'HOME':str(home),'CFFIXED_USER_HOME':str(home),
        'CEF_PROBE_DIAGNOSTIC':'1' if diagnostic else '0','TMPDIR':str(tmp),'PATH':'/usr/bin:/bin'},stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    try:
        output,_ = proc.communicate(timeout=40)
        print(('diagnostic' if diagnostic else 'strict') + ':', flush=True)
        print(output.decode(),end='')
        if proc.returncode and not (proc.returncode == 7 and not diagnostic): raise SystemExit('CEF exited '+str(proc.returncode))
    finally:
        try: os.killpg(proc.pid,signal.SIGKILL)
        except ProcessLookupError: pass
        proc.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('archive',type=Path)
    parser.add_argument('cmake',type=Path)
    args = parser.parse_args()
    h = hashlib.sha256()
    with args.archive.open('rb') as f:
        for block in iter(lambda:f.read(1024*1024), b''): h.update(block)
    if h.hexdigest()!=SHA256: raise SystemExit('unexpected CEF archive')
    with tempfile.TemporaryDirectory(dir='/private/tmp',prefix='uipilot-cef-media-') as td:
        root=Path(td)
        subprocess.run(['tar','-xjf',args.archive.resolve(),'-C',root],check=True)
        cef, = root.glob('cef_binary_*')
        build = root/'wrapper'
        subprocess.run([args.cmake,'-S',cef,'-B',build,'-G','Unix Makefiles',
                        '-DCMAKE_BUILD_TYPE=Release','-DUSE_SANDBOX=ON'],check=True)
        subprocess.run([args.cmake,'--build',build,'--target','libcef_dll_wrapper','-j','6'],check=True)
        host = assemble(cef,build/'libcef_dll_wrapper/libcef_dll_wrapper.a',root)
        exercise(host,root)
        exercise(host,root,True)


if __name__=='__main__': main()
