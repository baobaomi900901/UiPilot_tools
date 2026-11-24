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
