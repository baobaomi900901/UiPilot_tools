"""Real local subprocess tests; never execute CEF or read a signing identity."""
import os
from pathlib import Path
import subprocess
import tempfile
import time

root=Path(__file__).resolve().parents[1]
src=root/'src-tauri/macos-plugin-renderer'
fixtures=root/'scripts/fixtures/renderer-smoke'
with tempfile.TemporaryDirectory(dir='/private/tmp',prefix='uip-render-process-tests-') as temporary:
    tmp=Path(temporary)
    for name in ('driver','child'):
        args=['/usr/bin/clang','-arch','arm64','-Wall','-Wextra','-Werror','-I',src,fixtures/(name+'.c')]
        if name=='driver': args.append(src/'smoke.c')
        subprocess.run([*args,'-o',tmp/name],check=True)
    for case,expected in [('ok','0 1'),('media','0 1'),('mediaWrongTag','1 1'),('templates','0 1'),('templatesWrongTag','1 1'),('reject','2 0'),('slowpeer','3 0'),('partial','1 1'),('wrong','1 1'),
                          ('oversize','1 1'),('nonzero','1 1'),('crash','1 1'),('stall','3 1'),
                          ('descendant','3 1'),('live','0 1 1'),('live-wrong','1 1 0'),
                          ('live-reject','2 0 0'),('live-origin','1 1 0'),('live-extra','1 1 0'),('live-no-ready','3 1 0')]:
        work=tmp/case
        work.mkdir(mode=0o700)
        (work/'scenario').write_text(case)
        started=time.monotonic()
        result=subprocess.run([tmp/'driver',tmp/'child',work,case],capture_output=True,text=True,
                              env={'UIP_TEST_PARENT_ONLY':'must-not-propagate'},timeout=4,check=True)
        if result.stdout.strip()!=expected: raise RuntimeError(f'{case}: {result.stdout.strip()} != {expected}')
        if (work/'executed').exists() != (expected.split()[1]=='1'):
            raise RuntimeError(f'{case}: unexpected entry into child main')
        if case=='slowpeer' and time.monotonic()-started >= 2:
            raise RuntimeError('identity check outlived the cleanup allowance')
        if case=='descendant':
            pid=int((work/'descendant').read_text())
            try: os.kill(pid,0)
            except ProcessLookupError: pass
            else: raise RuntimeError('synthetic helper survived failure cleanup')
        print(case,expected)
