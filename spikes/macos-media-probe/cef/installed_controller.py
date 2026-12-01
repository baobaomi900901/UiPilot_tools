"""Private OSR controller regression; no system input, visible window or user data."""
import json
import mmap
import os
import socket
import shutil
import struct
import subprocess
import tempfile
import time
from templates import terminate


def recv(sock):
    def exact(n):
        data=bytearray()
        while len(data)<n:
            chunk=sock.recv(n-len(data))
            if not chunk: raise EOFError("retired browser")
            data.extend(chunk)
        return data
    size,=struct.unpack('!I',exact(4))
    if not 0<size<=65536: raise ValueError('invalid browser frame')
    return json.loads(exact(size))


def exercise_installed(host,root,driver):
    from installed_scroll import exercise_scroll
    exercise_scroll(host,root)
    home=root/'installed-home'
    home.mkdir(mode=0o700)
    env={'HOME':str(home),'CFFIXED_USER_HOME':str(home),'TMPDIR':str(home),'PATH':'/usr/bin:/bin'}
    source=subprocess.run([driver,'export_three_demo_surfaces','--ignored','--nocapture'],
        env=env,capture_output=True,text=True,check=True)
    entries=[json.loads(s.split(' ',1)[1]) for s in source.stdout.splitlines() if s.startswith('CEF_REFERENCE ')]
    window=next(i for i in entries if i['surface']=='window')
    updates=[json.loads(s.split(' ',1)[1])['update'] for s in source.stdout.splitlines() if s.startswith('CEF_UPDATE ')]
    native=subprocess.Popen([driver,'cef_demo_panel_driver','--ignored','--nocapture'],env=env,
        stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,start_new_session=True)
    def call(epoch,op,body=''):
        native.stdin.write(json.dumps(dict(surface='panel',epoch=epoch,operation=op,body=body))+'\n')
        native.stdin.flush()
        line=native.stdout.readline()
        if not line.startswith('CEF_ENDPOINT '): raise RuntimeError('missing native reply')
        reply=json.loads(line.split(' ',1)[1])
        if not reply['ok']: raise RuntimeError('rejected native call')
        return reply['value']
    try:
        while (line:=native.stdout.readline()) and 'CEF_ENDPOINT_READY' not in line: pass
        if not line: raise RuntimeError('no native endpoint')
        for epoch,independent in [(1,False),(1,True),(2,False),(2,True)]:
            with tempfile.TemporaryFile(dir=root) as slot:
                slot.truncate(24+2048*1536*4)
                client,child=socket.socketpair()
                with client,child,mmap.mmap(slot.fileno(),0) as pixels:
                    client.settimeout(12)
                    browser=subprocess.Popen([host],pass_fds=(child.fileno(),slot.fileno()),start_new_session=True,
                        env=env|{'UIPILOT_QA_CTL':str(child.fileno()),'UIPILOT_QA_PIXELS':str(slot.fileno())}
                               |({'UIPILOT_QA_WINDOW':'1'} if independent else {}))
                    child.close()
                    try:
                        hello=recv(client)
                        assert hello['op']=='blank'
                        origin=hello['origin']
                        def send(**fields):
                            raw=json.dumps(dict(origin=origin,**fields)).encode()
                            client.sendall(struct.pack('!I',len(raw))+raw)
                        if not independent: call(epoch,'open')
                        if not independent:
                            rows=[json.loads(call(epoch,'resource','dist/panel.'+ext)) for ext in ('html','js','css')]
                            headers=rows[0]
                        if independent:
                            # The native Window document independently emitted these exact resources
                            # and its two frozen Runtime updates. Reuse the Mac response headers.
                            rows=[headers|dict(path=p,mime=m,content=b) for p,(m,b) in window['assets'].items()]
                        send(op='mount',resources=rows)
                        ack=loaded=False
                        while not ack or not loaded:
                            packet=recv(client)
                            assert packet['origin']==origin
                            if packet['op']=='loaded':
                                loaded=True
                                if not independent:
                                    call(epoch,'submit')
                                    send(op='wake')
                                continue
                            assert packet['op']=='call'
                            body=packet['body']
                            if independent:
                                update=updates[epoch-1]
                                if body=='take': value=json.dumps(update)
                                else:
                                    assert body=='ack\n'+update['requestId']
                                    ack=True;value='true'
                            else:
                                op=body.split('\n')[0]
                                if body.startswith('{'): op='ack';ack=True
                                value=call(epoch,op,body)
                            send(op='reply',id=packet['id'],ok=True,value=value)
                        for _ in range(100):
                            if struct.unpack_from('Q',pixels,8)[0] and len(set(pixels[24:24+480*320*4:4]))>4: break
                            time.sleep(.05)
                        else: raise AssertionError('missing varied BGRA frame')
                        if not independent: call(epoch,'close')
                        client.close()
                        assert browser.wait(timeout=8)==0
                        print('installed', 'Window' if independent else 'Panel',epoch,'ACK, varied frame, EOF',flush=True)
                    finally: terminate(browser)
        native.stdin.close()
        assert native.wait(timeout=10)==0
    finally:
        terminate(native)
        # Cocoa can complete private preference writes just after browser exit.
        # Keep the isolated application root alive while removing only our HOME.
        for attempt in range(10):
            time.sleep(.1)
            try:
                shutil.rmtree(home)
                break
            except FileNotFoundError:
                break
            except OSError:
                if attempt==9: raise
