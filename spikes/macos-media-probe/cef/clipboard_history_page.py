"""Exercise the released history Panel on the installed CEF controller with fixed test replies."""
import argparse
import base64
import json
import mmap
from pathlib import Path
import re
import select
import socket
import struct
import subprocess
import tempfile
import time

from installed_controller import recv
from templates import terminate


def exercise(browser):
    root = Path(__file__).resolve().parents[3]
    dist = root / 'examples/public-plugins/com.uipilot.clipboard-history/package/dist'
    policy = re.search(r'const CSP: &str = "([^"]+)"', (
        root / 'src-tauri/src/public_plugins/panel_document_macos.rs').read_text())[1]
    icon = (dist.parent / 'icon.png').read_bytes()
    width, height = struct.unpack_from('!II', icon, 16)
    thumbnail = 'data:image/png;base64,' + base64.b64encode(icon).decode()
    mime = {'.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript'}
    rows = [dict(path='dist/' + p.name, mime=mime[p.suffix], policy=policy, cache='no-store',
                 options='nosniff', content=base64.b64encode(p.read_bytes()).decode())
            for p in sorted(dist.iterdir()) if p.name != 'runtime.js']
    with tempfile.TemporaryDirectory(dir='/private/tmp') as home, tempfile.TemporaryFile(dir=home) as slot:
        slot.truncate(24 + 2048 * 1536 * 4)
        client, child = socket.socketpair()
        with client, child, mmap.mmap(slot.fileno(), 0) as pixels:
            proc = subprocess.Popen([browser], pass_fds=(child.fileno(), slot.fileno()), start_new_session=True,
                env={'HOME':home, 'CFFIXED_USER_HOME':home, 'TMPDIR':home, 'PATH':'/usr/bin:/bin',
                     'UIPILOT_QA_CTL':str(child.fileno()), 'UIPILOT_QA_PIXELS':str(slot.fileno())})
            child.close()
            try:
                client.settimeout(10)
                hello = recv(client)
                assert hello['op'] == 'blank'
                origin = hello['origin']
                def send(op, **fields):
                    data = json.dumps(dict(origin=origin, op=op, **fields)).encode()
                    client.sendall(struct.pack('!I', len(data)) + data)
                send('mount', resources=rows)
                revision = 1
                ack = taken = armed = observed = False
                attempts = 0
                key = None
                request = 'public-request-0000000000000001'
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline and not observed:
                    if not select.select([client], [], [], .05)[0]:
                        if ack and revision == 1:
                            revision = 2
                            send('historyChanged')
                        elif armed:
                            armed = False
                            send('focus')
                            key = {'requestId':request, 'event':{'key':'ArrowDown','sessionEpoch':'1','routeSequence':'1'}}
                            send('keys', focus=True)
                        continue
                    packet = recv(client)
                    assert packet['origin'] == origin
                    if packet['op'] == 'loaded':
                        continue
                    assert packet['op'] == 'call'
                    body = packet['body']
                    value = 'null'
                    if body == 'ready':
                        value = '"light"'
                    elif body == 'take' and not taken:
                        taken = True
                        value = json.dumps(dict(requestId=request, sessionEpoch='1', input='', data={}, theme='light',
                                                platform='macos', invokedAt='2026-01-01T00:00:00Z'))
                    elif body.startswith('{'):
                        assert json.loads(body) == {'requestId':request, 'sessionEpoch':'1'}
                        ack = True
                        value = 'true'
                    elif body.startswith('history.list\n'):
                        # A legal 50-row collection can exceed the basic action reply bound.
                        entries = [dict(id=str(100 * revision + i),kind='text',textPreview='测试' * 30,
                                        capturedAt='2026-01-01T00:00:00Z') for i in range(50)]
                        for entry in entries[1:10]:
                            del entry['textPreview']
                            entry.update(kind='image', width=width, height=height, previewDataUrl=thumbnail)
                        value = json.dumps({'snapshot':{'revision':str(revision),'entries':entries}},
                                           ensure_ascii=False)
                        if revision == 2:
                            armed = True
                    elif body == 'keys.take':
                        value, key = json.dumps(key), None
                    elif body.startswith('keys.done\n'):
                        assert json.loads(body.split('\n', 1)[1])['routeSequence'] == '1'
                        send('key', key=13, repeat=False)
                    elif body.startswith('history.pasteSelected\n'):
                        assert json.loads(body.split('\n', 1)[1]) == {'id':'200','requestId':request}
                        attempts += 1
                        assert attempts <= 2
                        value = json.dumps({'outcome':'admitted','sequence':str(attempts)})
                    elif body.startswith('history.pasteObserved\n'):
                        assert body == 'history.pasteObserved\n' + str(attempts)
                        if attempts == 1:
                            value = json.dumps({'error':'ClipboardWriteFailed'})
                        else:
                            observed = True
                    elif body.startswith('status\n') and attempts == 1:
                        if json.loads(body.split('\n',1)[1])['status']['tone'] == 'error':
                            send('key', key=13, repeat=False)
                    elif body != 'keys.ready' and not body.startswith('status\n'):
                        raise AssertionError('unexpected operation: ' + body.split('\n')[0])
                    send('reply', id=packet['id'], ok=True, value=value)
                assert ack and attempts == 2 and observed, 'missing current row paste and retry after real CEF key dispatch'
                assert struct.unpack_from('Q',pixels,8)[0] and len(set(pixels[24:24+480*320*4:4])) > 4
                client.close()
                assert proc.wait(timeout=8) == 0
                print('original Panel: ACK, varied frame, list → change → focused row Enter → write failure → new Enter → single observation; fixture replies only')
            finally:
                terminate(proc)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('browser', type=Path)
    exercise(parser.parse_args().browser)
