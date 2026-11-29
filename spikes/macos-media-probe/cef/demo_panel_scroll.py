"""Run the unmodified demo Panel assets against the installed-client OSR test binary."""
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
import zlib

from installed_controller import recv
from templates import terminate


def save_frame(path, pixels):
    width,height=struct.unpack_from('II',pixels,16)
    bgra=pixels[24:24+width*height*4]
    rgba=bytearray(bgra)
    rgba[0::4],rgba[2::4]=bgra[2::4],bgra[0::4]
    def chunk(kind, data):
        return struct.pack('!I',len(data))+kind+data+struct.pack('!I',zlib.crc32(kind+data))
    lines=b''.join(b'\0'+rgba[start:start+width*4] for start in range(0,len(rgba),width*4))
    path.write_bytes(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('!2I5B',width,height,8,6,0,0,0))
                     +chunk(b'IDAT',zlib.compress(lines))+chunk(b'IEND',b''))


def exercise(browser_path, root, theme, frame_dir, early_theme=False, shortcut_case=None):
    repo = Path(__file__).resolve().parents[3]
    source = repo / 'examples/public-plugins/com.uipilot.demo-panel/package/dist'
    policy = re.search(r'const CSP: &str = "([^"]+)"', (
        repo / 'src-tauri/src/public_plugins/panel_document_macos.rs').read_text())[1]
    rows = [dict(path='dist/panel.'+ext, mime=mime, policy=policy, cache='no-store', options='nosniff',
                 content=base64.b64encode((source / ('panel.'+ext)).read_bytes()).decode())
            for ext,mime in [('html','text/html'),('css','text/css'),('js','text/javascript')]]
    if shortcut_case and shortcut_case not in ("menu", "claimed-escape"):
        # Use a disposable synthetic observer only in this separate keyboard test.
        js = base64.b64decode(rows[2]['content']).decode()
        if shortcut_case != 'demo':
            js = js.replace("if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f')",
                            "if (false)")
        js += """
window.addEventListener('keydown', event => {
  if (CLAIM) event.preventDefault()
  void window.uipilotPluginPanel.setStatus({message: JSON.stringify({
    key:event.key, code:event.code, meta:event.metaKey, trusted:event.isTrusted,
    consumed:event.defaultPrevented
  })})
})
""".replace('CLAIM', 'true' if shortcut_case == 'local' else 'false')
        if shortcut_case == 'arrows':
            js = base64.b64decode(rows[2]['content']).decode() + """
const field=document.createElement('textarea')
field.value='ab\\ncd'
field.style.cssText='position:fixed;left:160px;top:10px;width:100px'
document.body.prepend(field)
window.addEventListener('focus',()=>field.focus(),{once:true})
field.addEventListener('keydown',e=>setTimeout(()=>void window.uipilotPluginPanel.setStatus({
  message:JSON.stringify([e.key,e.code,e.isTrusted,field.value,field.selectionStart])
}),0))
field.setSelectionRange(1,1)
"""
        rows[2]['content'] = base64.b64encode(js.encode()).decode()
    if shortcut_case == 'claimed-escape':
        # Disposable page handler models a plugin consuming Escape at the end of dispatch.
        js = base64.b64decode(rows[2]['content']).decode() + """
window.addEventListener('keydown', function claim(e) {
  if (e.key !== 'Escape') return
  window.removeEventListener('keydown', claim)
  e.preventDefault()
  void window.uipilotPluginPanel.setStatus({message:'claimed-escape'})
})
"""
        rows[2]['content'] = base64.b64encode(js.encode()).decode()
    with tempfile.TemporaryDirectory(dir=root) as home, tempfile.TemporaryFile(dir=root) as slot:
        slot.truncate(24+2048*1536*4)
        client, child = socket.socketpair()
        with client,child,mmap.mmap(slot.fileno(),0) as pixels:
            browser=subprocess.Popen([browser_path], start_new_session=True,pass_fds=(child.fileno(),slot.fileno()),
                env=dict(HOME=home,CFFIXED_USER_HOME=home,TMPDIR=home,PATH='/usr/bin:/bin',
                         UIPILOT_QA_CTL=str(child.fileno()),UIPILOT_QA_PIXELS=str(slot.fileno())))
            child.close()
            try:
                client.settimeout(8)
                hello=recv(client)
                assert hello['op']=='blank'
                def send(**fields):
                    data=json.dumps(dict(origin=hello['origin'],**fields)).encode()
                    client.sendall(struct.pack('!I',len(data))+data)
                send(op='mount', resources=rows)
                def update(request_id, text, first=False):
                    loaded=not first
                    ack=taken=False
                    while not (loaded and ack):
                        packet=recv(client)
                        if packet['op']=='loaded':
                            loaded=True
                            continue
                        body=packet['body']
                        value='true'
                        if body=='ready' and early_theme:
                            value=json.dumps(theme)
                        elif body=='take':
                            if early_theme and first and not taken:
                                # Withhold the first Runtime DTO. Only the original static
                                # page and the admitted initial theme can produce this paint.
                                bg = bytes([248,247,247,255] if theme=='light' else [10,8,7,255])
                                fg = bytes([25,23,23,255] if theme=='light' else [246,244,244,255])
                                limit=time.monotonic()+4
                                while True:
                                    width,height=struct.unpack_from('II',pixels,16)
                                    surface=pixels[24:24+width*height*4]
                                    if surface[:4]==bg and surface.count(fg)>16:
                                        if frame_dir:
                                            save_frame(frame_dir / f'demo-panel-static-{theme}.png',pixels)
                                        print(f'{theme} staticTextPaintedBeforeRuntime=true')
                                        break
                                    if time.monotonic()>=limit:
                                        raise AssertionError('missing themed static content before first update')
                                    time.sleep(.01)
                            value='null' if taken else json.dumps(dict(requestId=request_id,sessionEpoch='1',
                                input=text,data={},theme=theme,platform='macos',invokedAt='2026-11-29T12:00:00Z'))
                            taken=True
                        elif body.startswith('storage\n'):
                            value='{}'
                        elif body.startswith('{'):
                            ack=json.loads(body)['requestId']==request_id
                        else:
                            assert body in ('keys.ready','ready')
                        send(op='reply',id=packet['id'],ok=True,value=value)

                update('qa-scroll','Viewport',first=True)
                def thumb():
                    width,height=struct.unpack_from('II',pixels,16)
                    if not width or height<24: return None
                    surface=pixels[24:24+width*height*4]
                    ys=[]
                    for y in range(4,height-4):
                        edge=(y*width+width-1)*4
                        center=edge-6*4
                        if surface[center:center+4]!=surface[edge:edge+4]: ys.append(y)
                    return (ys[0],ys[-1]) if len(ys)>=24 else None
                def wait(test):
                    end=time.monotonic()+4
                    while time.monotonic()<end:
                        observed=thumb()
                        if test(observed): return observed
                        time.sleep(.025)
                    raise AssertionError(f'Unexpected rendered thumb {thumb()}')
                # An initial unthemed paint can already contain the thumb.
                # Wait for the SDK update's opaque background before measuring
                # or saving the frame, rather than accepting that stale paint.
                background=bytes((10,8,7,255) if theme=='dark' else (248,247,247,255))
                initial=wait(lambda t:t and t[0]<=6 and pixels[24:28]==background)
                if frame_dir: save_frame(frame_dir / f"demo-panel-{theme}.png",pixels)
                if early_theme:
                    green = bytes([0x4a,0xa3,0x16,0xff])
                    def focus_dot():
                        width,height=struct.unpack_from('II',pixels,16)
                        return pixels[24:24+width*height*4].count(green)>12
                    assert not focus_dot(), 'the host input initially owns focus'
                    send(op='focus')
                    wait(lambda _:focus_dot())
                    if shortcut_case == 'claimed-escape':
                        send(op='shortcut', key=27, native=53, mods=0)
                        receipt=recv(client)
                        assert receipt['body'].startswith('status\n') and 'claimed-escape' in receipt['body']
                        send(op='reply', id=receipt['id'], ok=True, value='null')
                        assert not select.select([client], [], [], 0.15)[0], 'consumed Escape hid Panel'
                        print(theme, 'pluginPreventDefault=true', flush=True)
                        return
                    if shortcut_case == 'menu':
                        def expect_call(body, value='null'):
                            packet = recv(client)
                            assert packet['body'] == body, packet
                            send(op='reply', id=packet['id'], ok=True, value=value)
                        ticket = '028f7e44-ab4b-4627-92e0-2be7229dfefe'
                        send(op='shortcut', key=75, native=40, mods=8)
                        send(op='key', key=13)
                        expect_call('host.focus')
                        for cancel in (True, False):
                            send(op='actions', source='hostInput', sessionEpoch='1', ticket=ticket)
                            expect_call('actions.ready\n'+ticket)
                            if cancel:
                                send(op='shortcut', key=27, native=53, mods=0)
                            else:
                                send(op='key', key=13, repeat=True)
                                send(op='key', key=13)
                            expect_call('host.focus')
                            expect_call(('actions.restore' if cancel else 'actions.submit') + '\n' + ticket)
                        send(op='shortcut', key=27, native=53, mods=0)
                        expect_call('host.hide.admit', '"17"')
                        expect_call('host.hide.observed\n17')
                        expect_call('host.hide.commit\n17')
                        print(theme, 'contentEnter=true hostCancel=true hostEnter=true bareEscapeHide=true', flush=True)
                        return
                    if shortcut_case == 'arrows':
                        for key, native, name, caret in [(39,124,'ArrowRight',2),(40,125,'ArrowDown',5),
                                                         (38,126,'ArrowUp',2),(37,123,'ArrowLeft',1)]:
                            send(op='shortcut',key=key,mods=0,native=native)
                            packet=recv(client)
                            body=packet['body']
                            assert body.startswith('status\n'), body
                            received=json.loads(json.loads(body[7:])['status']['message'])
                            print('arrow',received,flush=True)
                            assert received == [name,name,True,'ab\ncd',caret]
                            send(op='reply',id=packet['id'],ok=True,value='null')
                        return
                    if shortcut_case:
                        send(op='shortcut',key=70,mods=8,native=3)
                        calls=[]
                        telemetry=None
                        client.settimeout(2)
                        while telemetry is None or (shortcut_case!='local' and 'host.focus' not in calls):
                            packet=recv(client)
                            body=packet['body']
                            if body.startswith('status\n'):
                                telemetry=json.loads(json.loads(body[7:])['status']['message'])
                            else:
                                assert body=='host.focus', body
                                calls.append(body)
                            send(op='reply',id=packet['id'],ok=True,value='null')
                        print(shortcut_case,telemetry,calls,flush=True)
                        assert telemetry==dict(key='f',code='KeyF',meta=True,trusted=True,
                                               consumed=shortcut_case!='fallback')
                        client.settimeout(.25)
                        try: extra=recv(client)
                        except socket.timeout: extra=None
                        assert extra is None and calls.count('host.focus')==(shortcut_case!='local')
                        return
                    send(op='blur')
                    wait(lambda _:not focus_dot())
                    print(f'{theme} originalFocusIndicator=host/content/host')
                x=473
                def click(y,down): send(op='mouse',x=x,y=y,down=down)
                def move(y,drag): send(op='move',x=x,y=y,drag=drag,leave=False)
                click(16,True)
                move(85,True)
                dragged=wait(lambda t:t and t[0]>initial[0]+35)
                send(op='mouse',x=480,y=85,down=False)
                move(30,False)
                time.sleep(.25)
                assert thumb()==dragged
                click(dragged[0]+10,True)
                move(dragged[0]-15,True)
                second=wait(lambda t:t and t[0]<dragged[0]-10)
                send(op='captureLost')
                time.sleep(.25)
                assert thumb()==second
                # A new track press must work after losing native capture.
                click(309,True)
                click(309,False)
                bottom=wait(lambda t:t and t[1]>=310)
                send(op='wheel',x=200,y=100,dx=0,dy=100)
                wait(lambda t:t and t[0]<bottom[0])
                send(op='resize',width=480,height=1200)
                wait(lambda t:struct.unpack_from('I',pixels,20)[0]==1200 and t is None)
                send(op='resize',width=480,height=320)
                wait(lambda t:t and t[0]<=6)
                send(op='wake')
                update('qa-long','Multiline content. ' * 60)
                shorter=wait(lambda t:t and 24<=t[1]-t[0]+1<initial[1]-initial[0]-20)
                print(f'dynamicThumbHeight={shorter[1]-shorter[0]+1}')
                print(f'demo Panel {theme} scrollbar top={initial} dragged={dragged} releaseStable=true '
                      f'captureLostStable=true trackBottom={bottom} wheel=true fitHidden=true')
            finally:
                client.close()
                try: browser.wait(timeout=5)
                except subprocess.TimeoutExpired: terminate(browser)
                time.sleep(.3)


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('browser',type=Path)
    parser.add_argument('--frames',type=Path,help='Existing directory for initial light and dark PNGs')
    parser.add_argument('--early-theme',action='store_true',help='Require visible static text before supplying any Runtime result')
    parser.add_argument('--shortcut-case',choices=['demo','local','fallback','arrows','menu','claimed-escape'])
    args=parser.parse_args()
    for theme in ('light','dark'):
        exercise(args.browser.resolve(strict=True),'/private/tmp',theme,args.frames,args.early_theme or bool(args.shortcut_case),args.shortcut_case)
