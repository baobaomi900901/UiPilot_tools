"""Exercise the real candidate CEF controller without an Apple signing identity."""
import json
import os
import secrets
import socket
import struct
import subprocess
import uuid

from templates import terminate


def exercise_live(host,root,driver):
    for sample in ('current','wrong-echo','wrong-request','early-ack','retired'):
        home=root/sample
        home.mkdir(mode=0o700)
        env={'HOME':str(home),'CFFIXED_USER_HOME':str(home),'TMPDIR':str(home),'PATH':'/usr/bin:/bin'}
        if sample=='early-ack': env['UIPILOT_QA_EARLY_ACK']='1'
        parent,child=socket.socketpair()
        with parent,child:
            parent.settimeout(15)
            cef=subprocess.Popen([host],env=env|{'UIPILOT_QA_TEMPLATES_CONTROL':'1','UIPILOT_QA_CHALLENGE_FD':str(child.fileno())},
                    pass_fds=(child.fileno(),),stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,start_new_session=True)
            child.close()
            try:
                nonce=secrets.token_bytes(16)
                parent.sendall(nonce)
                ready=bytearray()
                while len(ready)<76:
                    part=parent.recv(76-len(ready))
                    if not part: raise RuntimeError('early CEF exit')
                    ready.extend(part)
                assert ready[:8]==b'UIREADY1' and ready[8:24]==nonce
                origin=ready[24:60].decode()
                assert str(uuid.UUID(origin))==origin
                request=ready[60:].decode()
                assert len(request)==16 and all(c in '0123456789abcdef' for c in request)
                if sample=='early-ack':
                    assert parent.recv(1)==b''
                elif sample=='retired':
                    parent.shutdown(socket.SHUT_RDWR)
                else:
                    proc=subprocess.run([driver,'frozen_templates_abi_dto_for_owned_renderer','--ignored','--nocapture'],
                        cwd=home,env=env|{'UIPILOT_QA_FIRST_REQUEST':request},capture_output=True,text=True,check=True,timeout=8)
                    raw,=[line.removeprefix('FIXED_RUNTIME_DTO ').encode() for line in proc.stdout.splitlines() if line.startswith('FIXED_RUNTIME_DTO ')]
                    dto=json.loads(raw)
                    assert dto['requestId']=='public-request-'+request and dto['data']=={'ok':True,'filter':'签名验收','templates':[]}
                    if sample=='wrong-request':
                        dto['requestId']='public-request-0000000000000000'
                        raw=json.dumps(dto,ensure_ascii=False).encode()
                    if sample=='wrong-echo':ready[8]^=1
                    parent.sendall(ready+struct.pack('!I',len(raw))+raw)
                    parent.shutdown(socket.SHUT_WR)
                stdout=cef.communicate(timeout=10)[0]
                if sample=='current':
                    assert cef.returncode==0 and stdout.splitlines()==[b'templates-first-update-painted']
                else: assert cef.returncode==3 and not stdout
                print(sample,cef.returncode)
            finally:
                terminate(cef)
