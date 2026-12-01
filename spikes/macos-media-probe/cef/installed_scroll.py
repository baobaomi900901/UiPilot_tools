"""Observe a native Chromium scrollbar through pixels encoding the DOM's actual scrollTop."""
import base64
import json
import mmap
from pathlib import Path
import re
import socket
import struct
import subprocess
import tempfile
import time
from installed_controller import recv
from templates import terminate


def exercise_scroll(host, root):
    policy = re.search(r'const CSP: &str = "([^"]+)"', (
        Path(__file__).resolve().parents[3] / 'src-tauri/src/public_plugins/panel_document_macos.rs'
    ).read_text())[1]
    files = {
        'panel.html': ('text/html', '<link rel="stylesheet" href="scroll.css"><div id="box"><div></div></div>'
                       '<canvas width="1" height="1"></canvas><script src="scroll.js"></script>'),
        'scroll.css': ('text/css', 'body{margin:0}#box{height:180px;width:200px;overflow-y:scroll}'
                       '#box>div{height:1800px}#box::-webkit-scrollbar{width:20px;background:#eee}'
                       '#box::-webkit-scrollbar-thumb{background:#222}canvas{position:fixed;left:240px;top:0}'),
        'scroll.js': ('text/javascript', 'const box=document.querySelector("#box"),c=document.querySelector("canvas").getContext("2d");'
                      'function paint(){const y=Math.round(box.scrollTop);c.fillStyle="rgb(194,"+(y>>8)+","+(y&255)+")";'
                      'c.fillRect(0,0,1,1)}box.addEventListener("scroll",paint);paint()')
    }
    rows = [dict(path='dist/'+name, mime=mime, content=base64.b64encode(data.encode()).decode(),
                 policy=policy, cache='no-store',options='nosniff') for name,(mime,data) in files.items()]
    with tempfile.TemporaryDirectory(dir=root) as home, tempfile.TemporaryFile(dir=root) as slot:
        slot.truncate(24+2048*1536*4)
        client, child = socket.socketpair()
        with client,child,mmap.mmap(slot.fileno(),0) as pixels:
            browser=subprocess.Popen([host],start_new_session=True,pass_fds=(child.fileno(),slot.fileno()),
                env=dict(HOME=home,CFFIXED_USER_HOME=home,TMPDIR=home,PATH='/usr/bin:/bin',
                         UIPILOT_QA_CTL=str(child.fileno()),UIPILOT_QA_PIXELS=str(slot.fileno())))
            child.close()
            try:
                client.settimeout(10)
                hello=recv(client)
                assert hello['op']=='blank'
                def send(**packet):
                    data=json.dumps(dict(origin=hello['origin'],**packet)).encode()
                    client.sendall(struct.pack('!I',len(data))+data)
                def top():
                    blue,green,red,alpha=pixels[24+240*4:28+240*4]
                    return green*256+blue if (red,alpha)==(194,255) else None
                def wait(condition):
                    end=time.monotonic()+4
                    while time.monotonic()<end:
                        if condition(): return
                        time.sleep(.02)
                    raise AssertionError(f'scroll observation failed, scrollTop={top()}')
                send(op='mount',resources=rows)
                while recv(client)['op']!='loaded': pass
                wait(lambda: top()==0)
                send(op='mouse',x=190,y=8,down=True)
                send(op='move',x=190,y=110,drag=True,leave=False)
                wait(lambda: top() is not None and top()>300)
                dragged=top()
                send(op='mouse',x=480,y=111,down=False)
                time.sleep(.2)
                released=top()
                send(op='move',x=190,y=30,drag=False,leave=False)
                time.sleep(.4)
                assert top()==released and released>0
                # Grab the relocated thumb again, then retire capture before
                # the button-up (AppKit responder/window blur).
                send(op='mouse',x=190,y=111,down=True)
                send(op='move',x=190,y=88,drag=True,leave=False)
                wait(lambda: top() is not None and top()<released-50)
                send(op='captureLost')
                time.sleep(.2)
                cancelled=top()
                send(op='move',x=190,y=45,drag=False,leave=False)
                time.sleep(.4)
                assert top()==cancelled, (cancelled,top())
                client.close()
                assert browser.wait(timeout=8)==0
                print(f'Native scrollbar: initial=0 dragged={dragged} released={released} postRelease={released} postCancel={cancelled}')
            finally:
                client.close()
                try:
                    browser.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    terminate(browser)
                # The Cocoa preference daemon can finish a final asynchronous
                # write to this process's private HOME just after process exit.
                time.sleep(.3)
