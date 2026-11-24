"""Run against a staged ad-hoc app. Mutate only private clones and never start a CEF executable."""
import argparse
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

NAME='UiPilot Plugin Renderer'
SIGN='/usr/bin/codesign'

def receipt(app,status,exit_code):
    out=subprocess.run([app/'Contents/MacOS/UiPilot_tools','--plugin-renderer-preflight'],capture_output=True,timeout=90)
    assert (out.returncode,json.loads(out.stdout))==(exit_code,{'status':status,'rendererStarts':0})


def main(app):
    assert subprocess.run([SIGN,'--verify','--strict','--test-requirement',
                           '=anchor apple and identifier "com.apple.true"','/usr/bin/true']).returncode==0
    assert subprocess.run([SIGN,'--verify','--strict','--test-requirement',
                           '=anchor apple and identifier "com.uipilot.invalid"','/usr/bin/true']).returncode!=0
    receipt(app,'blockedSigningIdentity',3)
    with tempfile.TemporaryDirectory(dir='/private/tmp',prefix='uipilot-renderer-controls-') as td:
        clone=Path(td)/'Control.app'
        subprocess.run(['/bin/cp','-cR',app,clone],check=True)
        target=clone/'Contents/Helpers'/(NAME+'.app')
        fw=target/'Contents/Frameworks'
        renderer=fw/(NAME+' Helper (Renderer).app')
        # Re-seal all affected enclosing bundles: the precise role ID must still reject.
        rights=Path(td)/'jit.plist'
        rights.write_bytes(plistlib.dumps({'com.apple.security.cs.allow-jit':True}))
        for obj,extra in [(renderer,['--identifier','com.uipilot.wrong-role','--entitlements',rights]),
                          (target,[]),(clone,[])]:
            subprocess.run([SIGN,'--force','--sign','-','--options','runtime',*extra,obj],check=True)
        subprocess.run([SIGN,'--verify','--strict','--deep',clone],check=True)
        receipt(clone,'invalidRendererBundle',3)
        rights.write_bytes(plistlib.dumps({'com.apple.security.cs.allow-jit':True,'com.apple.security.get-task-allow':True}))
        for obj,extra in [(renderer,['--identifier','com.uipilot.launcher.plugin-renderer.helper.renderer','--entitlements',rights]),
                          (target,[]),(clone,[])]:
            subprocess.run([SIGN,'--force','--sign','-','--options','runtime',*extra,obj],check=True)
        subprocess.run([SIGN,'--verify','--strict','--deep',clone],check=True)
        receipt(clone,'invalidRendererBundle',3)
        shutil.rmtree(renderer)
        receipt(clone,'invalidRendererBundle',3)
    print('staged ad-hoc, wrong sealed role, excess role entitlement, missing role, and Apple requirement controls passed')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('staged_app',type=Path)
    main(parser.parse_args().staged_app.resolve(strict=True))
