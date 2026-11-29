"""Fixed Windows package asset/browser test; no plugin runtime or bridge."""
import base64
import json
import re
import subprocess
from pathlib import Path
from run import HERE


def export(root,sdk=False,demo=False):
    repo = HERE.parents[2]
    test = subprocess.run(['cargo','test','--locked','--offline','--manifest-path',
        repo/'src-tauri/Cargo.toml','--features','macos-plugin-runtime-acceptance',
        '--lib','export_three_demo_surfaces' if demo else 'export_cef_reference_surfaces','--','--ignored','--nocapture'],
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
    if sdk: emit_sdk(root,repo,test.stdout,demo)
    (root/'assets.inc').write_text('\n'.join(lines))

def bootstrap_sources(repo):
    rust = repo/'src-tauri/src'
    native = repo/'src-tauri/macos-plugin-panel'
    shared = '\n'.join(p.read_text() for p in [rust/'public_plugins/panel_action_json.js',
        rust/'panel_image_bridge.js',repo/'src/context-actions-ui.js',repo/'src/panel-context-actions.js'])
    panel=(native/'bootstrap.js').read_text().replace('/*__PANEL_CONTEXT_ACTIONS__*/',shared.replace('export function','function'))
    panel=panel.replace('/*__PANEL_SPEECH__*/',(rust/'panel_effects.js').read_text())
    window=(native/'window.js').read_text().replace('/*__WINDOW_JSON__*/',(rust/'public_plugins/panel_action_json.js').read_text())
    theme = (native/'theme.js').read_text()
    panel = panel.replace('/*__MACOS_THEME__*/', theme)
    window = window.replace('/*__MACOS_THEME__*/', theme)
    return panel, window


def emit_sdk(root, repo, trace, demo=False):
    panel, window = bootstrap_sources(repo)
    lines=['constexpr char kTemplatesVerify[]='+json.dumps((HERE/'templates-verify.js').read_text(),ensure_ascii=False)+';',
           'constexpr char kSdkVerify[]='+json.dumps((HERE/'sdk-verify.js').read_text(),ensure_ascii=False)+';',
           'constexpr char kPanelBootstrap[]='+json.dumps(panel)+';',
           'constexpr char kWindowBootstrap[]='+json.dumps(window)+';']
    items=[json.loads(line[len('CEF_UPDATE '):]) for line in trace.splitlines() if line.startswith('CEF_UPDATE ')]
    if len(items)!=(2 if demo else 4): raise ValueError('missing native document updates')
    for symbol, is_panel in [('Panel',True),('Window',False)]:
        dtos=[i['update'] for i in items if i['panel']==is_panel]
        if demo and is_panel: continue  # Supplied by the live Rust endpoint.
        def array(name, values):
            lines.append('constexpr const char* '+name+'[] = {'+','.join(json.dumps(v,ensure_ascii=False) for v in values)+'};')
        array('k'+symbol+'Update',[json.dumps(d,ensure_ascii=False,separators=(',',':')) for d in dtos])
        array('k'+symbol+'Ack',[(json.dumps({'sessionEpoch':d['sessionEpoch'],'requestId':d['requestId']},
              separators=(',',':')) if is_panel else 'ack\n'+d['requestId']) for d in dtos])
    (root/'sdk.inc').write_text('\n'.join(lines))
