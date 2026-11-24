"""Private anonymous pipe to an independent AppKit frame consumer."""
from contextlib import contextmanager
import os
from pathlib import Path
import secrets
import struct
import subprocess


@contextmanager
def native_frames(root, env):
    binary = root/'offscreen-view'
    subprocess.run(['/usr/bin/clang++', '-std=c++20', '-fobjc-arc', '-framework', 'AppKit',
                    '-framework', 'QuartzCore', '-framework', 'CoreGraphics',
                    Path(__file__).with_suffix('.mm'), '-o', binary], check=True)
    owner = secrets.randbelow(2**64-1)+1
    env = env | {'UIPILOT_QA_FRAME_OWNER':format(owner,'x')}
    header = struct.Struct('<Q8I')
    def frame(subject=owner, epoch=1, seq=1, length=614400, width=480):
        return header.pack(subject, 0x3152534f, 1, epoch, seq, width, 320, length, 0)
    pixels = bytes((248,247,247,255))*(480*160) + bytes(range(256))*(307200//256)
    for data in (frame(subject=owner ^ 1), frame(epoch=2), frame(width=481),
                 frame(length=2**32-1), frame()[:8], frame()+pixels[:2048],
                 frame()+pixels, frame()+pixels+frame()):
        result = subprocess.run([binary], input=data, env=env, capture_output=True, timeout=8)
        if (result.returncode != 3 or not result.stdout.endswith(b'closed-native-layer-cleared\n')
                or (len(data) >= 614440 and not result.stdout.startswith(b'offscreen-native-layer-painted 1\n'))):
            raise RuntimeError('invalid frame or truncated stream did not clear the native view')
    reader = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
    fd = reader.stdin.fileno()
    try:
        yield reader.stdin, {'UIPILOT_QA_FRAME_FD':str(fd),'UIPILOT_QA_FRAME_OWNER':format(owner,'x')}
        reader.stdin.close()
        reader.stdin = None
        output = reader.communicate(timeout=8)[0].decode().splitlines()
        expected = [f'{event} {epoch}' for epoch in (1,2) for event in
                    ('offscreen-native-layer-painted','retired-native-layer-cleared')]
        if reader.returncode or output != expected+['closed-native-layer-cleared']:
            raise RuntimeError(f'offscreen frame sequence failed: {output}')
        print('\n'.join(output))
    finally:
        if reader.stdin: reader.stdin.close()
        if reader.poll() is None: reader.kill()
        reader.wait()


@contextmanager
def interactive_frames(root, env, ime=False):
    import socket
    import tempfile
    binary = root/'interactive-view'
    subprocess.run(['/usr/bin/clang++','-std=c++20','-fobjc-arc','-framework','AppKit',
                    '-framework','QuartzCore','-framework','CoreGraphics',
                    Path(__file__).with_suffix('.mm'),'-o',binary],check=True)
    verify_interactive_disconnect(binary, env, root)
    owner = format(secrets.randbelow(2**64-1)+1,'x')
    browser, viewer = socket.socketpair()
    with tempfile.TemporaryFile(dir=root) as slot, browser, viewer:
        slot.truncate(8+48+640*400*4)  # kernel-zeroed lock and initial empty frame
        common = {'UIPILOT_QA_FRAME_OWNER':owner,'UIPILOT_QA_SLOT':str(slot.fileno())}
        if ime: common['UIPILOT_QA_IME']='1'
        proc = subprocess.Popen([binary], pass_fds=(slot.fileno(),viewer.fileno()),
            env=env | common | {'UIPILOT_QA_CONTROL':str(viewer.fileno())},stdout=subprocess.PIPE)
        viewer.close()
        try:
            yield browser, common | {'UIPILOT_QA_CONTROL':str(browser.fileno())}
            output = proc.communicate(timeout=10)[0].decode().splitlines()
            tail=['interactive-local-click','interactive-original-focused-field-typed','interactive-retired-clear 1']
            if ime: tail.append('ime-next-view-without-prior-responder')
            tail.extend(['interactive-retired-clear 2','interactive-closed-clear'])
            if (proc.returncode or len(output)!=len(tail)+2 or output[0]!='interactive-first-native-frame'
                    or not output[1].startswith('interactive-latest-frame-gap ') or output[2:]!=tail):
                raise RuntimeError(f'interactive AppKit view failed: {output}')
            print('\n'.join(output))
        finally:
            if proc.poll() is None: proc.kill()
            proc.wait()


def verify_interactive_disconnect(binary, env, root):
    """After a proven native draw, corrupt a boundary or lose the writer while it owns the slot."""
    import ctypes
    import mmap
    import select
    import socket
    import tempfile
    owner = 19
    meta = struct.Struct('<QQ6I2i')
    frame = [owner,1,1,480,320,1920,614400,1,0,0]
    swap = ctypes.CDLL('/usr/lib/libSystem.B.dylib').OSAtomicCompareAndSwap32Barrier
    swap.argtypes = (ctypes.c_int32,ctypes.c_int32,ctypes.c_void_p)
    swap.restype = ctypes.c_bool
    for field, invalid in ((None,0),(0,18),(2,2),(3,777),(5,1),(6,2**32-1)):
        producer, recipient = socket.socketpair()
        with tempfile.TemporaryFile(dir=root) as slot, producer, recipient:
            slot.truncate(1024056)
            with mmap.mmap(slot.fileno(),0) as memory:
                meta.pack_into(memory,8,*frame)
                memory[56:56+614400] = bytes(range(256))*2400
                proc = subprocess.Popen([binary],pass_fds=(slot.fileno(),recipient.fileno()),
                    env=env | {'UIPILOT_QA_FRAME_OWNER':format(owner,'x'),'UIPILOT_QA_SLOT':str(slot.fileno()),
                               'UIPILOT_QA_CONTROL':str(recipient.fileno())}, stdout=subprocess.PIPE)
                recipient.close()
                try:
                    if not select.select([proc.stdout],[],[],4)[0] or proc.stdout.readline()!=b'interactive-first-native-frame\n':
                        raise RuntimeError('initial native frame absent before negative test')
                    lock=ctypes.addressof(ctypes.c_uint32.from_buffer(memory))
                    if not swap(0,1,lock): raise RuntimeError('fixture failed to acquire shared slot')
                    if field is None:
                        producer.close()
                    else:
                        changed=frame.copy()
                        changed[1]=2
                        changed[field]=invalid
                        meta.pack_into(memory,8,*changed)
                        if not swap(1,0,lock): raise RuntimeError('fixture lost shared slot')
                    output=proc.communicate(timeout=4)[0]
                    if proc.returncode!=3 or output!=b'interactive-closed-clear\n':
                        raise RuntimeError('bad metadata or peer loss left native content visible')
                finally:
                    if proc.poll() is None: proc.kill()
                    proc.wait()
