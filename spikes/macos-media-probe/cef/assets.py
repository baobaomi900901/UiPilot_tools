"""Fixed Windows package asset/browser test; no plugin runtime or bridge."""
import base64
import json
import re
import subprocess
from pathlib import Path
from run import HERE


def export(root):
    repo = HERE.parents[2]
    test = subprocess.run(['cargo','test','--locked','--offline','--manifest-path',
        repo/'src-tauri/Cargo.toml','--features','macos-plugin-runtime-acceptance',
        '--lib','export_cef_reference_surfaces','--','--ignored','--nocapture'],
        cwd=repo,check=True,stdout=subprocess.PIPE,text=True)
    surfaces = [json.loads(s.removeprefix('CEF_REFERENCE ')) for s in test.stdout.splitlines()
                if s.startswith('CEF_REFERENCE ')]
    if [item['surface'] for item in surfaces] != ['panel','window']:
        raise ValueError('missing release surfaces')
    native = (repo/'src-tauri/macos-plugin-panel/port.m').read_text()
    rust = (repo/'src-tauri/src/public_plugins/panel_document_macos.rs').read_text()
    policy = re.search(r'const CSP: &str = "([^"]+)"',rust)[1]
    if f'policy = @"{policy}"' not in native:
        raise ValueError('response CSP differs')
    lines = ['constexpr char kPolicy[] = '+json.dumps(policy)+';',
             'constexpr char kVerify[] = '+json.dumps((HERE/'assets-verify.js').read_text())+';']
    for item in surfaces:
        surface = item['surface']
        lines.append('const Assets k'+surface.capitalize()+' = {')
        for path,(mime,encoded) in sorted(item['assets'].items()):
            data=base64.b64decode(encoded,validate=True)
            if not re.fullmatch(r'dist/(ui/)?[a-z-]+\.(html|js|css)',path) or path.endswith('/runtime.js'):
                raise ValueError('unexpected reference asset')
            binary=''.join('\\x%02x'%x for x in data)
            lines.append('{"%s",{"%s",std::string("%s",%d)}},'%(path,mime,binary,len(data)))
        lines.append('};')
    (root/'assets.inc').write_text('\n'.join(lines))
