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
import time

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


def assemble(cef, wrapper, root, assets=False, sdk=False, templates=False, concurrent=False, smoke_client=False, templates_client=False, first_endpoint=False, live_probe=False, demo=False, installed=False):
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
    if concurrent:
        fixture = base64.b64encode((HERE/'concurrent.html').read_bytes()).decode()
        with (root/'fixture.inc').open('a') as out:
            out.write('static constexpr char kConcurrent[] = "data:text/html;base64,'+fixture+'";\n')
        common.append('-DUIPILOT_CEF_CONCURRENT')
    if demo: common.append('-DUIPILOT_CEF_DEMO_PANEL')
    if templates: common.append('-DUIPILOT_CEF_TEMPLATES')
    if sdk: common.append('-DUIPILOT_CEF_SDK')
    if assets: common.append('-DUIPILOT_CEF_ASSETS')
    if installed:
        common.extend(["-DUIPILOT_INSTALLED_PROBE","-DUIPILOT_RUNTIME_LOCAL_QA"])
    if live_probe: common.append("-DUIPILOT_SIGNED_LIVE_PROBE")
    if first_endpoint: common.append("-DUIPILOT_FIRST_ENDPOINT_PROBE")
    if templates_client:
        from templates_material import generate
        generate(root)
        common.extend(["-DUIPILOT_SIGNED_TEMPLATES","-DUIPILOT_CEF_ASSETS","-DUIPILOT_CEF_SDK"])
    if smoke_client or templates_client:
        fixture = base64.b64encode((HERE/'concurrent.html').read_bytes()).decode()
        (root/'media-url.inc').write_text('static constexpr char kMediaUrl[] = "data:text/html;base64,'+fixture+'";\n')
    source = 'smoke_client_probe.mm' if smoke_client or templates_client else 'assets.mm' if assets else 'host.mm'
    for src, dest in [(source, host), ('helper.cc', root/'Helper')]:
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


def exercise(host, root, diagnostic=False, sound_block=False, assets=False, sdk=False, concurrent=False, crash_first=False, client_mode=None):
    mode = client_mode or ('concurrent-crash' if crash_first else 'concurrent' if concurrent else 'sdk' if sdk else 'assets' if assets else 'context-block' if sound_block else 'diagnostic' if diagnostic else 'strict')
    home = root / (mode + '-home')
    home.mkdir(mode=0o700)
    tmp = home/'tmp'
    tmp.mkdir(mode=0o700)
    proc = subprocess.Popen([host],start_new_session=True,env={'HOME':str(home),'CFFIXED_USER_HOME':str(home),
        **({'UIPILOT_QA_BLANK_CONTROL':'1'} if client_mode=='blank-control' else {}),
        **({'UIPILOT_QA_TEMPLATES_CONTROL':'1'} if client_mode=='templates-control' else {}),
        'CEF_PROBE_CRASH_FIRST':'1' if crash_first else '0',
        'CEF_PROBE_DIAGNOSTIC':'1' if diagnostic else '0','CEF_PROBE_SOUND_BLOCK':'1' if sound_block else '0','TMPDIR':str(tmp),'PATH':'/usr/bin:/bin'},stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    try:
        try: output,_ = proc.communicate(timeout=40)
        except subprocess.TimeoutExpired as timeout:
            print((timeout.stdout or b'').decode(),end=''); raise
        print(mode + ':', flush=True)
        print(output.decode(),end='')
        if proc.returncode and not (proc.returncode == 7 and mode == 'strict'):
            raise SystemExit('CEF exited '+str(proc.returncode))
        if client_mode:
            expected='blank-closed' if client_mode=='blank-control' else 'templates-first-update-painted' if client_mode=='templates-control' else 'fixed-media-clocks-advanced-muted-speech-absent'
            if output.decode().splitlines()!=[expected]: raise SystemExit('incomplete controller receipt')
        if concurrent:
            lines=output.decode().splitlines()
            expected={'A':[1,2], 'B':[1,2,3,4,5], 'A2':[4,5]}
            for surface, phases in expected.items():
                observed=[int(line.split()[2].split('=')[1]) for line in lines if line.startswith(f'clock {surface} ')]
                if observed!=phases: raise SystemExit('missing document clock evidence')
            marks=[line for line in lines if not line.startswith(('clock ','concurrent-active ','replacement-active '))]
            expected_marks=['both-clocks-advanced-muted']
            if crash_first:
                expected_marks+=['first-current-reply-held','first-renderer-exit-watch-armed','first-renderer-crash-requested','first-renderer-crashed-old-reply-denied',
                                 'first-renderer-exit-observed']
            expected_marks+=['first-closed-second-still-active','survivor-clocks-advanced-muted']
            if crash_first: expected_marks.append('old-renderer-reply-denied-at-replacement')
            if marks!=expected_marks+['replacement-and-survivor-clocks-advanced-muted']:
                raise SystemExit('incomplete concurrent media lifecycle')
        if sdk:
            lines = output.decode().splitlines()
            ops = [line for line in lines if line.startswith('CEF_OP ')]
            expected = [f'CEF_OP {surface} {epoch} {op}' for epoch in (1,2)
                        for surface in ('panel','window')
                        for op in (('keys.ready','ready','take','ack') if surface=='panel' else ('take','ack'))]
            if (ops != expected or lines.count('late-reply-rejected') != 3 or
                lines.count('retired-sdk-call-denied') != 4 or
                any(lines.count(surface+'-original-dom-updated') != 2 for surface in ('panel','window'))):
                raise SystemExit('incomplete SDK receipts')
        if sound_block:
            playback = ['blankMutedBeforeLoad','targetMutedBeforeFixedPlayback','mediaActiveMuted',
                        'mediaClocksAdvancedSpeechAbsentMuted']
            expected = ['isolatedContextDefaultSoundBlocked','browserCreatedMuted',*playback,
                        'rendererCrashedMuted',*playback]
            if output.decode().splitlines() != expected:
                raise SystemExit('unexpected context-block receipt sequence')
    finally:
        try: os.killpg(proc.pid,signal.SIGKILL)
        except ProcessLookupError: pass
        proc.wait()
        # Cocoa may flush private HOME metadata after Chromium helpers exit.
        # Keep the parent alive while that completes, then remove only this run's home.
        time.sleep(1)
        shutil.rmtree(home)


def main():
    parser = argparse.ArgumentParser()
    modes=parser.add_mutually_exclusive_group()
    modes.add_argument('--installed-client',action='store_true',help='verify installed Panel and Window controller resources, SDK updates and OSR frames')
    modes.add_argument('--templates-runtime-client',action='store_true',help='exercise the signed live controller with a fixed local QuickJS service')
    modes.add_argument('--templates-endpoint',action='store_true',help='connect the candidate Templates controller to an isolated real Mac Rust first-update endpoint')
    modes.add_argument('--templates-client',action='store_true',help='verify the signed candidate Templates controller standalone')
    modes.add_argument('--smoke-client',action='store_true',help='exercise the candidate media controller in an independent CEF test app')
    modes.add_argument('--concurrent-crash',action='store_true',help='crash only the first owned renderer and verify its replacement')
    modes.add_argument('--concurrent',action='store_true',help='run two isolated simultaneous media contexts')
    modes.add_argument('--ime',action='store_true',help='exercise local AppKit composition and CEF UTF-16 input')
    modes.add_argument('--interactive',action='store_true',help='exercise resized OSR, coalesced frames and local-only input')
    modes.add_argument('--frames',action='store_true',help='present two original Templates frames in an isolated offscreen native view')
    modes.add_argument('--templates',action='store_true',help='exercise the original Templates editor, QuickJS actions and private storage')
    modes.add_argument('--three-demos', action='store_true', help='run the three fixed frozen Windows references against local Mac acceptance components')
    modes.add_argument('--sdk',action='store_true',help='exercise document-start SDK transport and first updates')
    modes.add_argument('--assets',action='store_true',help='run isolated original package asset loading instead of media probes')
    parser.add_argument('archive',type=Path)
    parser.add_argument('cmake',type=Path)
    args = parser.parse_args()
    templates = args.templates or args.frames or args.interactive or args.ime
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
        sdk = args.sdk or args.three_demos
        if args.assets or sdk or templates:
            from assets import export
            export(root,sdk or templates,args.three_demos)
        host = assemble(cef,build/'libcef_dll_wrapper/libcef_dll_wrapper.a',root,args.assets or sdk or templates,sdk or templates,templates,concurrent=args.concurrent or args.concurrent_crash,smoke_client=args.smoke_client,templates_client=args.installed_client or args.templates_client or args.templates_endpoint or args.templates_runtime_client,first_endpoint=args.templates_endpoint,live_probe=args.templates_runtime_client,demo=args.three_demos,installed=args.installed_client)
        if args.installed_client:
            from installed_controller import exercise_installed
            from templates import driver_binary
            exercise_installed(host,root,driver_binary())
            return
        if args.three_demos:
            from templates import driver_binary, exercise as exercise_templates
            driver = driver_binary()
            outcome = subprocess.run([driver, 'three_demo_return_frozen_service_and_copy'], check=True, stdout=subprocess.PIPE, text=True)
            if '1 passed;' not in outcome.stdout:
                raise RuntimeError('missing MainResult service test')
            print('frozen MainResult published; copy admitted once into test sink', flush=True)
            exercise_templates(host, root, driver, demo=True)
            return
        if args.templates_runtime_client:
            from templates import driver_binary
            from templates_live_probe import exercise_live
            exercise_live(host,root,driver_binary(live=True))
            return
        if args.templates_endpoint:
            from templates import driver_binary, exercise_first_endpoint
            exercise_first_endpoint(host,root,driver_binary())
            return
        if args.templates_client:
            for mode in ("blank-control","media-control","templates-control"):
                exercise(host,root,client_mode=mode)
            return
        if args.smoke_client:
            exercise(host,root,client_mode="blank-control")
            exercise(host,root,client_mode="media-control")
            return
        if args.concurrent or args.concurrent_crash:
            exercise(host,root,concurrent=True,crash_first=args.concurrent_crash)
            return
        if templates:
            from templates import driver_binary, exercise as exercise_templates
            exercise_templates(host,root,driver_binary(),frames=args.frames,interactive=args.interactive,ime=args.ime)
            return
        if args.assets or args.sdk:
            exercise(host,root,assets=True,sdk=args.sdk)
            return
        exercise(host,root)
        exercise(host,root,True)
        exercise(host,root,sound_block=True)


if __name__=='__main__': main()
