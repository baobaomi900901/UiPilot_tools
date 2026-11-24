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
FILES = {
    'panel.html': '7a6a1fd7e659a18bbe60dcb3a3f637cb052d4c967b660611f2835ad4af7d2c7f',
    'panel.css': 'f7f4c8cc6ced17cfbdcfc1a50ad89851497a731e6b9f170d11aceb5475003bb8',
    'panel.js': '328674ee2d4636d1825b50c076eafdc650324922831e03c3025daea8551e5635',
    'ui/action-panel.js': '21c3fa8214690efa00f140b27d9066485d029976c94b2e486a8123464d5a67a0',
    'ui/form.js': 'fa081c8e5101d7c563edbaae9fa2b28840ceb7488ee8ceb162ab5442a9ec89fe',
    'ui/ui.css': 'e30af29508eabb6efb9b2e3f6acf1fd53cad334a78522116cdb51f065f2a296a',
    'ui/ui.js': '45b3d3fb743ef128b16b6fe0612a64114506b99fdc09ad08baac2fde458097b2',
}


def generate(out):
    native = ROOT/'src-tauri/macos-plugin-panel'
    policy = re.search(r'const CSP: &str = "([^"]+)"', (ROOT/'src-tauri/src/public_plugins/panel_document_macos.rs').read_text())[1]
    if f'policy = @"{policy}"' not in (native/'port.m').read_text():
        raise ValueError('inconsistent Panel CSP')
    data = ['constexpr char kPolicy[]='+json.dumps(policy)+';', 'const Assets kPanel={']
    for short in FILES:
        path='dist/'+short
        body=subprocess.check_output(['git','--no-replace-objects','show',TREE+path],cwd=ROOT)
        if hashlib.sha256(body).hexdigest()!=FILES[short]:
            raise ValueError('unexpected frozen Templates asset: '+path)
        mime={'.css':'text/css','.html':'text/html','.js':'text/javascript'}[Path(short).suffix]
        escaped=''.join('\\x%02x'%c for c in body)
        data.append('{"%s",{"%s",std::string("%s",%d)}},'%(path,mime,escaped,len(body)))
    data.append('};')
    update=dict(sessionEpoch='1',requestId='public-request-0000000000000011',input='验收1',
                theme='light',platform='macos',invokedAt='2026-11-25T00:10:00+08:00',
                data=dict(ok=True,filter='验收1',templates=[dict(id='template-1',revision=1,title='验收1 预设')]))
    compact=lambda data: json.dumps(data,ensure_ascii=False,separators=(',',':'))
    for name,value in [('kFixedUpdate',compact(update)),('kFixedAck',compact({k:update[k] for k in ('sessionEpoch','requestId')})),
                       ('kFixedVerify',(HERE/'sdk-verify.js').read_text())]:
        data.append(f'constexpr char {name}[]='+json.dumps(value)+';')
    (out/'templates-assets.inc').write_text('\n'.join(data)+'\n')
    panel,_=bootstrap_sources(ROOT)
    (out/'sdk.inc').write_text('#pragma once\nconstexpr char kPanelBootstrap[]='+json.dumps(panel)+';\nconstexpr char kWindowBootstrap[]="";\n')
