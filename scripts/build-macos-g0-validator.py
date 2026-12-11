#!/usr/bin/env python3
"""Build an INTERNAL-ONLY G0 app. Never executes Provider or the resulting app."""
from __future__ import annotations
import argparse, hashlib, json, os, platform, plistlib, shutil, subprocess, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
G0_CONFIG = ROOT / 'src-tauri/tauri.g0.conf.json'
DIAGNOSTIC_VERSION = '0.1.0-g0.3.1-directory-diagnostics.1'
ROLE_DIAGNOSTIC_VERSION = '0.1.0-g0.3.1-directory-diagnostics.2'
ANCESTRY_DIAGNOSTIC_VERSION = '0.1.0-g0.3.1-directory-diagnostics.3'
CANDIDATE2_VERSION = '0.1.0-g0.4.0-internal.1'
CANDIDATE2_MANIFEST_SHA = '67cacf01ae14bd2efbdfc6d36c117c1f9b5fa6edf0e3399999843c6374ef07b2'
CANDIDATE2_HELPER_SHA = '83c9e8c44ed4550bfe292724a81e28973f894df9abcca738a4dc044dd00e982c'
MANIFEST_PINS = {
    '0.1.0-g0.3.1': 'bf893204d2578c31f19872deef91e1b426caf7154ec2ab393e5653a9768f9cf1',
    DIAGNOSTIC_VERSION: '37bd4025043ac19f866c774e1313fdf96948c815a5147426354019e14aadfddc',
    ROLE_DIAGNOSTIC_VERSION: 'be4e6731a700cb52cad39bff434c258db3a038379f697624193b7ba7203c7212',
    ANCESTRY_DIAGNOSTIC_VERSION: 'cb9a6ed9675e6ab9e4b6362b8c0e0edd38b564d29d0236970905adfb4cf10a2a',
    CANDIDATE2_VERSION: CANDIDATE2_MANIFEST_SHA,
}
CANDIDATE2_MANIFEST_PINS = {CANDIDATE2_MANIFEST_SHA}
COMPARISON_MANIFEST_PINS = {'2948e826ec798e812149386f5986b884afff48f201b20c629091f7eaaf1e9f8c'}
DIAGNOSTIC_SCHEMA_PINS = {
    DIAGNOSTIC_VERSION: 'fa02c34bdc40e5c47d1ffc898bf3065cef9626a79e427c893c2030d83a623daa',
    ROLE_DIAGNOSTIC_VERSION: '0c91c7ea50df5129757c6bdbf64018cca18a59acc4bcec256f754febc9c21465',
    ANCESTRY_DIAGNOSTIC_VERSION: '814916892c9e4ef8d4ef9ca840ee287f991b0147640b03250ab0f4b807be9823',
    CANDIDATE2_VERSION: '814916892c9e4ef8d4ef9ca840ee287f991b0147640b03250ab0f4b807be9823',
}

def sha(path: Path) -> str:
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def validate_package(root: Path, *, manifest_pins=None, helper_sha=CANDIDATE2_HELPER_SHA) -> dict:
    pins = MANIFEST_PINS if manifest_pins is None else manifest_pins
    root = root.resolve(strict=True)
    manifest_path = root / 'manifest.json'
    if manifest_path.is_symlink():
        raise ValueError('Symlink in package')
    content = manifest_path.read_bytes()
    manifest_digest = hashlib.sha256(content).hexdigest()
    if manifest_digest not in pins.values():
        raise ValueError('Unreviewed Provider manifest')
    manifest = json.loads(content)
    if pins.get(manifest.get('package_version')) != manifest_digest:
        raise ValueError('Provider package version does not match its manifest pin')
    if (manifest['redistribution'] != 'uipilot_internal_only'
        or manifest['candidate_contract'] != ('g0-candidate-2' if manifest['package_version'] == CANDIDATE2_VERSION else 'g0-candidate-1')
        or manifest['features']['screenshot_probe_v1']['validation_stage'] != 'g0_pending'):
        raise ValueError('Unexpected integration permission or contract stage')
    if (set(manifest['file_sizes']) != set(manifest['files'])
        or manifest['files'].get('bin/mac-acc-provider') != manifest['binary']['sha256']):
        raise ValueError('Provider manifest inventories disagree')
    if manifest['package_version'] == CANDIDATE2_VERSION:
        feature = manifest['features']['screenshot_probe_v1']
        if (manifest['binary']['sha256'] != helper_sha
            or feature.get('contract_revision') != 'g0-candidate-2'
            or feature.get('domain_id') != 'axwindow_rooted_v1'
            or feature.get('association_policy') != 'reject_if_exclusions_v1'
            or not manifest.get('geometry_implemented')):
            raise ValueError('Candidate-2 metadata mismatch')
        for name, digest in {
            'contracts/g0-candidate-2/screenshot.schema.json': '7fae8c4204b1478c9ce5a3c28de56e5d324832775cc2f6512626eda5bbe89505',
            'contracts/g0-candidate-2/examples.json': 'd6c423b35d3c1ba6d1235ca5f28fe89c3c3dc123efd751aef7ca926a795115a7',
            'contracts/g0-candidate-2/negative-examples.json': '90c7c366a544fbaa16dc3080c15601959fb1f87ca73ec630a386c91a4c00f6cc',
            'contracts/g0-candidate-2/d05-fixtures.json': '9ccc34039fb8433847587595a3f2b2f3147e6f15a414ed3ac3ca717c2c7cf432',
            'contracts/g0-candidate-2/TASK3_MATERIALS_SHA256SUMS': 'dc5f5f221dc26f9ba765ab3fb72c8341965640c632c9ec4c0d8d1014b15045d3',
        }.items():
            if manifest['files'].get(name) != digest:
                raise ValueError('Candidate-2 contract input mismatch: ' + name)
    diagnostics_schema = DIAGNOSTIC_SCHEMA_PINS.get(manifest['package_version'])
    if diagnostics_schema and manifest['files'].get('directory-diagnostics.schema.json') != diagnostics_schema:
        raise ValueError('Unexpected diagnostics schema for Provider version')
    expected = set(manifest['files']) | {'manifest.json', 'SHA256SUMS'}
    actual = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file() or p.is_symlink()}
    if actual != expected:
        raise ValueError('Unexpected or missing package file')
    for name, digest in manifest['files'].items():
        relative = Path(name)
        if relative.is_absolute() or any(p in ('', '.', '..') for p in relative.parts):
            raise ValueError('Unsafe package path')
        target = root / relative
        if any(p.is_symlink() for p in [target, *target.parents] if p != root.parent):
            raise ValueError('Symlink in package')
        if not target.is_file() or target.stat().st_size != manifest['file_sizes'][name] or sha(target) != digest:
            raise ValueError('Provider file mismatch: ' + name)
    verify_checksums(root / 'SHA256SUMS', manifest['files'] | {'manifest.json': manifest_digest})
    return manifest

def validate_comparison_package(root: Path) -> dict:
    root = root.resolve(strict=True)
    manifest_path = root / 'manifest.json'
    if manifest_path.is_symlink() or sha(manifest_path) not in COMPARISON_MANIFEST_PINS:
        raise ValueError('Unreviewed comparison manifest')
    manifest = json.loads(manifest_path.read_bytes())
    if (manifest.get('experiment_revision') != 'app-hit-comparison-1'
        or manifest.get('comparison_only') is not True or manifest.get('publish_allowed') is not False
        or manifest.get('redistribution') != 'uipilot_internal_only'
        or manifest.get('binary', {}).get('identifier') != 'dev.macacc.app-hit-compare'
        or manifest.get('binary', {}).get('sha256') != manifest.get('files', {}).get('bin/mac-acc-app-hit-compare')
        or set(manifest['files']) != set(manifest['file_sizes'])):
        raise ValueError('Unexpected comparison metadata')
    expected = set(manifest['files']) | {'manifest.json', 'SHA256SUMS'}
    actual = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file() or p.is_symlink()}
    if expected != actual:
        raise ValueError('Unexpected comparison inventory')
    for name, digest in manifest['files'].items():
        relative = Path(name)
        if relative.is_absolute() or any(part in ('', '.', '..') for part in relative.parts):
            raise ValueError('Unsafe comparison path')
        path = root / relative
        if any(p.is_symlink() for p in [path, *path.parents] if p != root.parent):
            raise ValueError('Symlink in comparison package')
        if not path.is_file() or path.stat().st_size != manifest['file_sizes'][name] or sha(path) != digest:
            raise ValueError('Comparison file mismatch: ' + name)
    verify_checksums(root / 'SHA256SUMS', manifest['files'] | {'manifest.json':sha(manifest_path)})
    return manifest

def verify_checksums(path: Path, expected: dict) -> None:
    if path.is_symlink():
        raise ValueError('Symlink in package')
    checks = {}
    for line in path.read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        name = name.removeprefix('*')
        if name in checks or expected.get(name) != digest:
            raise ValueError('Invalid SHA256SUMS entry')
        checks[name] = digest
    if checks != expected:
        raise ValueError('Incomplete SHA256SUMS')

def run(args, *, env=None, cwd=ROOT) -> str:
    return subprocess.check_output([str(a) for a in args], cwd=cwd, env=env,
                                   text=True, stderr=subprocess.STDOUT).strip()

def signing(path: Path, env: dict) -> dict:
    output = run(['codesign', '-d', '--verbose=4', path], env=env)
    values = dict(line.split('=', 1) for line in output.splitlines() if '=' in line)
    xml = run(['codesign', '--display', '--xml', '--entitlements', '-', path], env=env)
    start = xml.find('<?xml')
    entitlements = plistlib.loads(xml[start:].encode()) if start >= 0 else {}
    return {'identifier': values.get('Identifier'), 'team': values.get('TeamIdentifier'),
            'signature': values.get('Signature'), 'entitlements': entitlements}

def build(provider: Path, output: Path, comparison: Path | None = None) -> dict:
    if 'UIPILOT_G0_CANDIDATE2_DIR' in os.environ:
        raise ValueError('Candidate-2 fixture input is forbidden for packaging')
    if not CANDIDATE2_MANIFEST_PINS:
        raise ValueError('Candidate-2 package and manifest pin are not yet available')
    if platform.system() != 'Darwin' or platform.machine() != 'arm64':
        raise ValueError('Use a native Apple Silicon Mac')
    manifest = validate_package(provider)
    if (manifest.get('candidate_contract') != 'g0-candidate-2'
        or sha(provider / 'manifest.json') not in CANDIDATE2_MANIFEST_PINS):
        raise ValueError('Candidate-2 package and manifest pin mismatch')
    comparison_manifest = validate_comparison_package(comparison) if comparison else None
    if comparison: comparison = comparison.resolve()
    version = manifest['package_version']
    manifest_sha256 = MANIFEST_PINS[version]
    diagnostic = version in DIAGNOSTIC_SCHEMA_PINS
    provider = provider.resolve()
    output = output.expanduser().resolve()
    if output.exists() or output.is_relative_to(ROOT):
        raise ValueError('Output must be a new internal directory outside the source repository')
    if run(['git', 'status', '--porcelain']):
        raise ValueError('Commit host sources before packaging; dirty host builds are not silently published')
    commit = run(['git', 'rev-parse', 'HEAD'])
    env = {k:v for k,v in os.environ.items() if not k.startswith('DYLD_')}
    cache = Path.home() / 'Library/Caches/UiPilotBuild'
    tools = [cache / 'toolchain/bin', Path.home() / '.nvm/versions/node/v22.22.1/bin']
    env['PATH'] = ':'.join(str(p) for p in tools if p.is_dir()) + ':' + env.get('PATH', '/usr/bin:/bin')
    if (cache / 'cargo').is_dir():
        env.setdefault('CARGO_HOME', str(cache / 'cargo'))
    env.setdefault('CARGO_TARGET_DIR', str(cache / 'target'))
    env['UIPILOT_G0_PROVIDER_PACKAGE'] = str(provider)
    run(['codesign', '--verify', '--strict', '--verbose=2', provider / 'bin/mac-acc-provider'], env=env)
    upstream_helper_signing = signing(provider / 'bin/mac-acc-provider', env)
    if (upstream_helper_signing['identifier'] != 'dev.macacc.provider'
        or upstream_helper_signing['signature'] != 'adhoc' or upstream_helper_signing['entitlements']):
        raise ValueError('Unexpected upstream helper signature/entitlements')
    rust = run(['rustc', '-vV'], env=env)
    if 'host: aarch64-apple-darwin' not in rust:
        raise ValueError('Native arm64 Rust toolchain required')
    if int(run(['node', '-p', 'process.versions.node.split(".")[0]'], env=env)) < 22:
        raise ValueError('Node 22+ required')
    config = json.loads(G0_CONFIG.read_text())
    if version == CANDIDATE2_VERSION:
        config['productName'] = 'UiPilot G0 Finder Comparison' if comparison else 'UiPilot G0 Candidate 2 Click Lock'
        config['app']['windows'][0]['title'] = 'UiPilot · 访达命中对照' if comparison else 'UiPilot · G0 Candidate 2 点击锁定验证'
    elif version == ANCESTRY_DIAGNOSTIC_VERSION:
        config['productName'] = 'UiPilot G0 Finder Ancestry Diagnostics'
        config['app']['windows'][0]['title'] = 'UiPilot · G0 访达归属诊断'
    elif version == ROLE_DIAGNOSTIC_VERSION:
        config['productName'] = 'UiPilot G0 Finder Role Diagnostics'
        config['app']['windows'][0]['title'] = 'UiPilot · G0 访达角色诊断'
    elif diagnostic:
        config['productName'] = 'UiPilot G0 Directory Diagnostics'
        config['app']['windows'][0]['title'] = 'UiPilot · G0 目录诊断'
    bundle_id = 'com.uipilot.g0.finder-comparison' if comparison else 'com.uipilot.launcher'
    if comparison: config['identifier'] = bundle_id
    product_name = config['productName']
    bundle_name = f'{product_name}.app'
    command = ['npm', 'run', 'tauri', '--', 'build', '--features', 'macos-g0-validator',
               '--bundles', 'app', '--config', json.dumps(config)]
    output.parent.mkdir(parents=True, exist_ok=True)
    log = run(command, env=env)
    if run(['git', 'rev-parse', 'HEAD']) != commit or run(['git', 'status', '--porcelain']):
        raise ValueError('Host source changed during build')
    if validate_package(provider) != manifest:
        raise ValueError('Provider package changed during build')
    app_source = Path(env['CARGO_TARGET_DIR']) / 'aarch64-apple-darwin/release/bundle/macos' / bundle_name
    with tempfile.TemporaryDirectory(prefix='uipilot-g0-internal-', dir=output.parent) as temp:
        stage = Path(temp) / 'delivery'
        stage.mkdir()
        app = stage / bundle_name
        run(['ditto', app_source, app], env=env)
        contents = app / 'Contents'
        resources = contents / 'Resources/mac-acc-provider'
        resources.mkdir()
        for name, digest in (manifest['files'] | {'manifest.json': manifest_sha256}).items():
            if name == 'bin/mac-acc-provider':
                continue
            target = resources / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(provider / name, target)
            if sha(target) != digest:
                raise ValueError(f'Provider resource changed during copy: {name}')
        shutil.copy2(provider / 'SHA256SUMS', resources / 'SHA256SUMS')
        verify_checksums(resources / 'SHA256SUMS', manifest['files'] | {'manifest.json': manifest_sha256})
        helper = contents / 'Helpers/mac-acc-provider'
        helper.parent.mkdir(exist_ok=True)
        shutil.copy2(provider / 'bin/mac-acc-provider', helper)
        if sha(helper) != manifest['binary']['sha256']:
            raise ValueError('Provider executable changed during copy')
        run(['codesign', '--force', '--sign', '-', '--identifier', 'dev.macacc.provider', '--timestamp=none', helper], env=env)
        helper_signing = signing(helper, env)
        if (helper_signing['identifier'] != 'dev.macacc.provider'
            or helper_signing['signature'] != 'adhoc' or helper_signing['entitlements']):
            raise ValueError('Unexpected helper signature/entitlements')
        comparison_embedding = {}
        if comparison_manifest:
            if validate_comparison_package(comparison) != comparison_manifest:
                raise ValueError('Comparison package changed during build')
            source = comparison / 'bin/mac-acc-app-hit-compare'
            run(['codesign', '--verify', '--strict', source], env=env)
            upstream_signing = signing(source, env)
            if (upstream_signing['identifier'] != 'dev.macacc.app-hit-compare'
                or upstream_signing['signature'] != 'adhoc' or upstream_signing['entitlements']):
                raise ValueError('Unexpected comparison upstream signing')
            compare_helper = contents / 'Helpers/mac-acc-app-hit-compare'
            shutil.copy2(source, compare_helper)
            if sha(compare_helper) != comparison_manifest['binary']['sha256']:
                raise ValueError('Comparison helper changed during copy')
            run(['codesign', '--force', '--sign', '-', '--identifier', 'dev.macacc.app-hit-compare', '--timestamp=none', compare_helper], env=env)
            compare_signing = signing(compare_helper, env)
            if (compare_signing['identifier'] != 'dev.macacc.app-hit-compare'
                or compare_signing['signature'] != 'adhoc' or compare_signing['entitlements']):
                raise ValueError('Unexpected comparison helper signature')
            compare_resources = contents / 'Resources/app-hit-comparison'
            compare_resources.mkdir()
            for name in list(comparison_manifest['files']) + ['manifest.json', 'SHA256SUMS']:
                if name == 'bin/mac-acc-app-hit-compare': continue
                target = compare_resources / name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(comparison / name, target)
                if sha(target) != sha(comparison / name):
                    raise ValueError('Comparison resource changed during copy: ' + name)
            comparison_embedding = {'comparison_manifest_sha256':sha(comparison / 'manifest.json'),
                'comparison_upstream_helper_sha256': comparison_manifest['binary']['sha256'],
                'comparison_embedded_helper_sha256':sha(compare_helper), 'comparison_source':comparison_manifest['source'],
                'comparison_upstream_signing':upstream_signing, 'comparison_embedded_signing':compare_signing}
        embedding = {
            **comparison_embedding,
            'internal_only': True, 'redistribution': 'uipilot_internal_only',
            'validation_stage': 'g0_pending', 'contract_revision': 'g0-candidate-2',
            'source_commit': commit, 'source_dirty': False,
            'provider_source': manifest['source'], 'provider_package_version': manifest['package_version'],
            'upstream_manifest_sha256': manifest_sha256,
            'upstream_helper_sha256': manifest['binary']['sha256'], 'upstream_helper_signing': upstream_helper_signing,
            'embedded_helper_sha256': sha(helper), 'embedded_helper_signing': helper_signing,
            'host_expected_identifier': bundle_id,
            'helper_topology': 'ordinary Contents/Helpers/mac-acc-provider; docs/schema in Resources',
            'tcc_attribution': 'pending_real_host_user_observation',
            'shutdown_policy': 'stdin EOF; wait 3s; owned Child SIGTERM; wait 1s; SIGKILL; 100ms reap grace; stderr foreground 250ms then tracked background 2s',
        }
        (resources / 'embedding.json').write_text(json.dumps(embedding, ensure_ascii=False, indent=2) + '\n')
        # Inside out; no sandbox/inherit/AppleEvents/screen-capture/AX entitlements.
        run(['codesign', '--force', '--sign', '-', '--identifier', bundle_id, '--timestamp=none', app], env=env)
        run(['codesign', '--verify', '--deep', '--strict', app], env=env)
        run(['node', 'scripts/verify-macos-bundle.mjs', '--identifier', bundle_id, app], env=env)
        host_signing = signing(app, env)
        if (host_signing['identifier'] != bundle_id
            or host_signing['signature'] != 'adhoc' or host_signing['entitlements']):
            raise ValueError('Unexpected host signature/entitlements')
        info = plistlib.loads((contents / 'Info.plist').read_bytes())
        executable = contents / 'MacOS' / info['CFBundleExecutable']
        if info['CFBundleIdentifier'] != bundle_id or info['LSMinimumSystemVersion'] != '15.7.4':
            raise ValueError('Unexpected app identity/deployment target')
        if info.get('CFBundleName') != product_name or info.get('CFBundleDisplayName') != product_name:
            raise ValueError('Unexpected G0 bundle display name')
        binaries = [executable, helper] + ([compare_helper] if comparison_manifest else [])
        for binary in binaries:
            if run(['lipo', '-archs', binary], env=env) != 'arm64':
                raise ValueError('Unexpected architecture')
            dependencies = run(['otool', '-L', binary], env=env)
            if any(line.strip().startswith(('@rpath/', '@loader_path/', '@executable_path/')) for line in dependencies.splitlines()[1:]):
                raise ValueError('Unexpected non-system runtime dependency')
        inventory = {str(p.relative_to(app)): sha(p) for p in sorted(app.rglob('*')) if p.is_file()}
        delivery = {**embedding, 'app': str(output / app.name), 'host_signing': host_signing,
                    'host_executable_sha256': sha(executable), 'files': inventory,
                    'rust': rust, 'node': run(['node', '--version'], env=env),
                    'build_host': {'architecture': platform.machine(), 'macos': run(['sw_vers', '-productVersion'],env=env), 'os_build': run(['sw_vers','-buildVersion'],env=env), 'chip': run(['sysctl','-n','machdep.cpu.brand_string'],env=env)},
                    'native_acceptance': 'pending', 'provider_executed_by_builder': False}
        (stage / 'delivery.json').write_text(json.dumps(delivery, ensure_ascii=False, indent=2) + '\n')
        (stage / 'delivery.sha256').write_text(f'{sha(stage / "delivery.json")}  delivery.json\n')
        (stage / 'build.log').write_text(log + '\n')
        diagnostic_notes = (
            'Finder directory diagnostic only. The candidate does not fix Finder.\n'
            'After reproducing and ending the overlay, open 测试日志 and find child_exit.actual.stderr_diagnostics.\n'
            'For a delayed reap, wait for reaps[].finished in 完整状态 and read stderr_diagnostics.\n'
            'An empty list does not establish that the AX directory is complete.\n'
        ) if diagnostic else ''
        if version == CANDIDATE2_VERSION:
            diagnostic_notes = ('Candidate-2 internal validation only; Finder with excluded entries cannot produce a green box.\n'
                'For a pending stderr report use report_id in 完整状态 / reaps and wait for finished; incomplete means EOF was not observed.\n')
        elif version == ANCESTRY_DIAGNOSTIC_VERSION:
            diagnostic_notes += (
                'Find directory.AXScrollArea.ancestry and copy the exact stage, kind and ancestry_class record.\n'
                '复制日志 copies the test event list, including a normal child_exit report.\n'
            )
        elif version == ROLE_DIAGNOSTIC_VERSION:
            diagnostic_notes += 'Find directory.AXRole.classification in that array and copy the exact stage, kind and role_class record.\n'
        if comparison_manifest:
            diagnostic_notes += ('Finder comparison is explicitly enabled before capture; results are diagnostic only and never produce a frame.\n'
                'The independent comparison helper may report permission_denied even if the normal Provider is trusted; TCC attribution remains pending user observation.\n'
                'The Finder comparison does not prove a control is the same as the frozen pixels.\n')
        (stage / 'README.txt').write_text(
            'UiPilot G0 internal native validator — INTERNAL ONLY; no public redistribution\n\n'
            f'Open {bundle_name} from Finder. It opens the dedicated G0 page.\n'
            'First human test: click “1. 被动握手” once. Observe trusted, child_exit and whether any extra GUI/prompt appears.\n'
            'Do not click the capture button until this first observation is confirmed.\n'
            'Only after explicit capture: opaque per-screen overlays intercept input; move probes, drag selects freely, Esc ends.\n'
            'Permissions are never requested automatically. Enable/revoke in System Settings only when the user chooses.\n'
            'TCC responsible identity and native overlay behavior remain g0_pending.\n'
            'The normal screenshot feature/editor is not enabled. No Windows main was merged.\n'
            + diagnostic_notes + 'Source commit: ' + commit + '\nHost dirty: false\n'
            'See delivery.json for signing, hashes and exact metadata. Provider docs/permission/notices are inside Resources.\n'
        )
        stage.rename(output)
    return delivery

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--provider-package', required=True, type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--comparison-package', type=Path)
    parser.add_argument('--check-only', action='store_true')
    args = parser.parse_args()
    if args.check_only:
        manifest = validate_package(args.provider_package)
        result = {'verified_manifest_sha256': MANIFEST_PINS[manifest['package_version']], 'package_version': manifest['package_version'], 'provider_executed': False}
        if args.comparison_package:
            validate_comparison_package(args.comparison_package)
            result['comparison_manifest_sha256'] = sha(args.comparison_package / 'manifest.json')
        print(json.dumps(result))
    else:
        if args.output is None:
            parser.error('--output is required when building')
        result = build(args.provider_package, args.output, args.comparison_package)
        print(json.dumps({k:result[k] for k in ['app','source_commit','source_dirty','upstream_manifest_sha256','upstream_helper_sha256','embedded_helper_sha256','host_executable_sha256','validation_stage']}, indent=2))

if __name__ == '__main__':
    main()
