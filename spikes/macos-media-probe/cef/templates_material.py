"""Generate only the reviewed, fixed Templates Panel surface for staging."""
import hashlib
import json
from pathlib import Path
import re
import subprocess

from assets import bootstrap_sources

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TREE = 'bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-templates/package/'
MATERIAL = json.loads((ROOT/'src-tauri/macos-plugin-renderer/templates-material.json').read_text())
MAGIC = b'UiPilotTemplates1\n'


def read_material():
    tree=TREE.rstrip('/')
    listing=subprocess.check_output(['git','--no-replace-objects','ls-tree','-r','-z',tree],cwd=ROOT)
    rows=[item.split(b'\t',1) for item in listing.split(b'\0') if item]
    if any(not meta.startswith(b'100644 blob ') for meta,_ in rows) or [p.decode() for _,p in rows]!=[f['path'] for f in MATERIAL]:
        raise ValueError('unexpected Templates tree')
    result={}
    for item in MATERIAL:
        name=item['path']
        contents=subprocess.check_output(['git','--no-replace-objects','show',TREE+name],cwd=ROOT)
        if len(contents)!=item['bytes'] or hashlib.sha256(contents).hexdigest()!=item['sha256']:
            raise ValueError('unexpected Templates material')
        result[name]=contents
    return result


def generate(out, package=None):
    material=read_material()
    if package is not None:
        # A single fixed-order, fixed-size blob. Names never come from the resource at runtime.
        with package.open('xb') as f:
            f.write(MAGIC)
            for body in material.values(): f.write(body)
    native = ROOT/'src-tauri/macos-plugin-panel'
    policy = re.search(r'const CSP: &str = "([^"]+)"', (ROOT/'src-tauri/src/public_plugins/panel_document_macos.rs').read_text())[1]
    if f'policy = @"{policy}"' not in (native/'port.m').read_text():
        raise ValueError('inconsistent Panel CSP')
    data = ['constexpr char kPolicy[]='+json.dumps(policy)+';', 'const Assets kPanel={']
    for path,body in material.items():
        if path in ('plugin.json','dist/runtime.js'): continue
        mime={'.css':'text/css','.html':'text/html','.js':'text/javascript'}[Path(path).suffix]
        escaped=''.join('\\x%02x'%c for c in body)
        data.append('{"%s",{"%s",std::string("%s",%d)}},'%(path,mime,escaped,len(body)))
    data.append('};')
    update=dict(sessionEpoch='1',requestId='public-request-0000000000000011',input='验收1',
                theme='light',platform='macos',invokedAt='2026-11-25T00:10:00+08:00',
                data=dict(ok=True,filter='验收1',templates=[dict(id='template-1',revision=1,title='验收1 预设')]))
    compact=lambda data: json.dumps(data,ensure_ascii=False,separators=(',',':'))
    for name,value in [('kFixedUpdate',compact(update)),('kFixedAck',compact({k:update[k] for k in ('sessionEpoch','requestId')})),
                       ('kFixedVerify',(HERE/'sdk-verify.js').read_text())]:
        data.append(f'constexpr char {name}[]='+json.dumps(value,ensure_ascii=False)+';')
    (out/'templates-assets.inc').write_text('\n'.join(data)+'\n')
    panel,window=bootstrap_sources(ROOT)
    (out/'sdk.inc').write_text('#pragma once\nconstexpr char kPanelBootstrap[]='+json.dumps(panel,ensure_ascii=False)+';\n#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)\nconstexpr char kWindowBootstrap[]='+json.dumps(window,ensure_ascii=False)+';\n#else\nconstexpr char kWindowBootstrap[]="";\n#endif\n')
