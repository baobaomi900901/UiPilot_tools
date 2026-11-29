"""Run the fixed original Templates page with an independently compiled Rust action fixture."""
import json
import os
from pathlib import Path
import signal
import subprocess


def driver_binary(live=False):
    repo = Path(__file__).resolve().parents[3]
    build = subprocess.run(['cargo','test','--locked','--offline','--manifest-path',repo/'src-tauri/Cargo.toml',
        '--features',('macos-plugin-runtime-acceptance,macos-plugin-renderer-acceptance' if live else 'macos-plugin-runtime-acceptance'),'--lib','--no-run','--message-format=json'],
        cwd=repo,check=True,stdout=subprocess.PIPE,text=True)
    events = map(json.loads,build.stdout.splitlines())
    binaries = [Path(e['executable']) for e in events if e.get('reason')=='compiler-artifact'
                and e.get('profile',{}).get('test') and e.get('executable')]
    if len(binaries) != 1:
        raise ValueError('expected the Mac host library test executable')
    return binaries[0]


def exercise(host, root, driver, frames=False, interactive=False, ime=False, demo=False):
    home = root/'templates-home'
    tmp = home/'tmp'
    tmp.mkdir(mode=0o700, parents=True)
    env = {'HOME':str(home),'CFFIXED_USER_HOME':str(home),'TMPDIR':str(tmp),'PATH':'/usr/bin:/bin'}
    native = subprocess.Popen([driver,'cef_demo_panel_driver' if demo else 'cef_templates_action_driver','--ignored','--nocapture'],
        env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,
        start_new_session=True)
    try:
        # Only the native host inherits these two anonymous pipes. It sets CLOEXEC before CefInitialize.
        response, request = native.stdout.fileno(), native.stdin.fileno()
        from contextlib import ExitStack
        from osr_view import native_frames, interactive_frames
        with ExitStack() as stack:
            mode = (lambda root, env: interactive_frames(root, env, ime)) if interactive or ime else native_frames
            sink, extra = stack.enter_context(mode(root, env)) if frames or interactive or ime else (None, {})
            exercise_browser(host, env | extra, response, request, sink, native, demo)
    finally:
        terminate(native)
        native.stdout.close()


def exercise_browser(host, env, response, request, sink, native, demo):
    fd = (sink.fileno(),) if sink else ()
    if "UIPILOT_QA_SLOT" in env: fd += (int(env["UIPILOT_QA_SLOT"]),)
    browser = subprocess.Popen([host], start_new_session=True, pass_fds=(response, request, *fd),
        env=env | {'UIPILOT_QA_RESPONSE_FD':str(response),'UIPILOT_QA_REQUEST_FD':str(request)},
        stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    try:
        if sink: sink.close()  # EOF now tracks the CEF browser process, even on a crash.
        native.stdin.close()
        output = browser.communicate(timeout=60)[0].decode().splitlines()
        for line in output:
            print(line)
        expected = ['template-previewed-and-saved','retired-sdk-call-denied',
                    'late-reply-replayed-before-current','late-reply-rejected',
                    'template-reopened-loaded-and-previewed','retired-sdk-call-denied']
        if demo:
            expected = []
            for epoch in (1, 2):
                for surface in ('panel', 'window'):
                    ops = ['keys.ready','ready','take','storage','storage','ack'] if surface == 'panel' else ['take','ack']
                    for op in ops:
                        expected.append(f'CEF_OP {surface} {epoch} {op}')
                    expected.extend([surface+'-original-dom-updated','retired-sdk-call-denied'])
            observed = [line for line in output if line.startswith('CEF_OP ') or line.endswith(('original-dom-updated','sdk-call-denied'))]
            if observed != expected or output.count('late-reply-rejected') != 3 or output.count('late-reply-replayed-before-current') != 3:
                raise RuntimeError('incomplete three-demo receipts')
        if 'UIPILOT_QA_IME' in env:
            expected = ['ime-old-composition-denied','ime-invalid-utf16-denied',
                        'ime-trusted-input-committed','ime-retiring-composition-cancelled',
                        *expected[:4],'ime-retired-epoch-denied',*expected[4:]]
        if browser.returncode or (not demo and output != expected):
            raise RuntimeError('original Templates browser did not complete the expected interaction')
        if native.wait(timeout=10):
            raise RuntimeError('Rust endpoint failed its persistence or lifecycle checks')
    finally:
        terminate(browser)


def terminate(proc):
    try:
        os.killpg(proc.pid,signal.SIGKILL)
    except ProcessLookupError:
        pass
    proc.wait()


def exercise_first_endpoint(host, root, driver):
    for sample in ('valid','filtered','missing','wrong-session','wrong-request'):
        home=root/('first-'+sample)
        home.mkdir(mode=0o700)
        env={'HOME':str(home),'CFFIXED_USER_HOME':str(home),'TMPDIR':str(home),'PATH':'/usr/bin:/bin'}
        native=subprocess.Popen([driver,'cef_candidate_templates_first_update_driver','--ignored','--nocapture'],
                                env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,start_new_session=True)
        try:
            response,request=native.stdout.fileno(),native.stdin.fileno()
            env.update(UIPILOT_QA_RESPONSE_FD=str(response),UIPILOT_QA_REQUEST_FD=str(request),
                       UIPILOT_QA_TEMPLATES_CONTROL='1',UIPILOT_QA_FIRST_SAMPLE=sample)
            browser=subprocess.Popen([host],pass_fds=(response,request),env=env,start_new_session=True,
                                     stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
            try:
                native.stdin.close()
                lines=browser.communicate(timeout=30)[0].decode().splitlines()
                want='candidate-runtime-first-update-painted' if sample in ('valid','filtered') else 'candidate-first-update-rejected'
                if browser.returncode or lines!=[want] or native.wait(timeout=10):
                    raise RuntimeError('candidate Templates endpoint failed: '+sample)
                print(sample,want)
            finally:
                terminate(browser)
        finally:
            terminate(native)
            native.stdout.close()
