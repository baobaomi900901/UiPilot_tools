"""Run the unmodified demo Panel assets against the installed-client OSR test binary."""
import base64
import json
import mmap
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time

from installed_controller import recv
from templates import terminate


def exercise(browser_path, root, theme):
    repo = Path(__file__).resolve().parents[3]
    source = repo / 'examples/public-plugins/com.uipilot.demo-panel/package/dist'
    policy = re.search(r'const CSP: &str = "([^"]+)"', (
        repo / 'src-tauri/src/public_plugins/panel_document_macos.rs').read_text())[1]
    rows = [dict(path='dist/panel.'+ext, mime=mime, policy=policy, cache='no-store', options='nosniff',
                 content=base64.b64encode((source / ('panel.'+ext)).read_bytes()).decode())
            for ext,mime in [('html','text/html'),('css','text/css'),('js','text/javascript')]]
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
                loaded=ack=taken=False
                while not (loaded and ack):
                    packet=recv(client)
                    if packet['op']=='loaded':
                        loaded=True
                        continue
                    body=packet['body']
                    value='true'
                    if body=='take':
                        value='null' if taken else json.dumps(dict(requestId='qa-scroll',sessionEpoch='1',
                            input='Viewport',data={},theme=theme,platform='macos',invokedAt='2026-11-29T12:00:00Z'))
                        taken=True
                    elif body.startswith('storage\n'):
                        value='{}'
                    elif body.startswith('{'):
                        ack=json.loads(body)['requestId']=='qa-scroll'
                    else:
                        assert body in ('keys.ready','ready')
                    send(op='reply',id=packet['id'],ok=True,value=value)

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
                initial=wait(lambda t:t and t[0]<=6)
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
                print(f'demo Panel {theme} scrollbar top={initial} dragged={dragged} releaseStable=true '
                      f'captureLostStable=true trackBottom={bottom} wheel=true fitHidden=true')
            finally:
                client.close()
                try: browser.wait(timeout=5)
                except subprocess.TimeoutExpired: terminate(browser)
                time.sleep(.3)


if __name__=='__main__':
    for theme in ('light','dark'):
        exercise(Path(sys.argv[1]).resolve(strict=True),'/private/tmp',theme)
