#!/usr/bin/env python3
"""Build an INTERNAL-ONLY G0 app. Never executes Provider or the resulting app."""
from __future__ import annotations
import argparse, hashlib, json, os, platform, plistlib, shutil, stat, subprocess, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
G0_CONFIG = ROOT / 'src-tauri/tauri.g0.conf.json'
MANIFEST_SHA256 = 'bf893204d2578c31f19872deef91e1b426caf7154ec2ab393e5653a9768f9cf1'

def sha(path: Path) -> str:
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def validate_package(root: Path) -> dict:
    root = root.resolve(strict=True)
    if sha(root / 'manifest.json') != MANIFEST_SHA256:
        raise ValueError('Unreviewed Provider manifest')
    manifest = json.loads((root / 'manifest.json').read_text())
    if (manifest['redistribution'] != 'uipilot_internal_only'
        or manifest['candidate_contract'] != 'g0-candidate-1'
        or manifest['features']['screenshot_probe_v1']['validation_stage'] != 'g0_pending'):
        raise ValueError('Unexpected integration permission or contract stage')
    expected = set(manifest['files']) | {'manifest.json', 'SHA256SUMS'}
    actual = {str(p.relative_to(root)) for p in root.rglob('*') if p.is_file() or p.is_symlink()}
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
    checks = {}
    for line in (root / 'SHA256SUMS').read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        name = name.lstrip('*')
        if name in checks or name not in expected - {'SHA256SUMS'} or sha(root / name) != digest:
            raise ValueError('Invalid SHA256SUMS entry')
        checks[name] = digest
    if set(checks) != expected - {'SHA256SUMS'}:
        raise ValueError('Incomplete SHA256SUMS')
    return manifest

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

def build(provider: Path, output: Path) -> dict:
    if platform.system() != 'Darwin' or platform.machine() != 'arm64':
        raise ValueError('Use a native Apple Silicon Mac')
    manifest = validate_package(provider)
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
    rust = run(['rustc', '-vV'], env=env)
    if 'host: aarch64-apple-darwin' not in rust:
        raise ValueError('Native arm64 Rust toolchain required')
    if int(run(['node', '-p', 'process.versions.node.split(".")[0]'], env=env)) < 22:
        raise ValueError('Node 22+ required')
    product_name = json.loads(G0_CONFIG.read_text())['productName']
    bundle_name = product_name + '.app'
    command = ['npm', 'run', 'tauri', '--', 'build', '--features', 'macos-g0-validator',
               '--bundles', 'app', '--config', str(G0_CONFIG)]
    output.parent.mkdir(parents=True, exist_ok=True)
    log = run(command, env=env)
    if run(['git', 'rev-parse', 'HEAD']) != commit or run(['git', 'status', '--porcelain']):
        raise ValueError('Host source changed during build')
    validate_package(provider)
    app_source = Path(env['CARGO_TARGET_DIR']) / 'aarch64-apple-darwin/release/bundle/macos' / bundle_name
    with tempfile.TemporaryDirectory(prefix='uipilot-g0-internal-', dir=output.parent) as temp:
        stage = Path(temp) / 'delivery'
        stage.mkdir()
        app = stage / bundle_name
        run(['ditto', app_source, app], env=env)
        contents = app / 'Contents'
        resources = contents / 'Resources/mac-acc-provider'
        resources.mkdir()
        for item in provider.iterdir():
            if item.name == 'bin':
                continue
            if item.is_dir():
                shutil.copytree(item, resources / item.name)
            else:
                shutil.copy2(item, resources / item.name)
        helper = contents / 'Helpers/mac-acc-provider'
        helper.parent.mkdir(exist_ok=True)
        shutil.copy2(provider / 'bin/mac-acc-provider', helper)
        assert sha(helper) == manifest['binary']['sha256']
        run(['codesign', '--force', '--sign', '-', '--identifier', 'dev.macacc.provider', '--timestamp=none', helper], env=env)
        helper_signing = signing(helper, env)
        if helper_signing['identifier'] != 'dev.macacc.provider' or helper_signing['entitlements']:
            raise ValueError('Unexpected helper signature/entitlements')
        embedding = {
            'internal_only': True, 'redistribution': 'uipilot_internal_only',
            'validation_stage': 'g0_pending', 'contract_revision': 'g0-candidate-1',
            'source_commit': commit, 'source_dirty': False,
            'provider_source': manifest['source'], 'provider_package_version': manifest['package_version'],
            'upstream_manifest_sha256': MANIFEST_SHA256,
            'upstream_helper_sha256': manifest['binary']['sha256'],
            'embedded_helper_sha256': sha(helper), 'embedded_helper_signing': helper_signing,
            'host_expected_identifier': 'com.uipilot.launcher',
            'helper_topology': 'ordinary Contents/Helpers/mac-acc-provider; docs/schema in Resources',
            'tcc_attribution': 'pending_real_host_user_observation',
            'shutdown_policy': 'stdin EOF; wait 3s; owned Child SIGTERM; wait 1s; SIGKILL; 100ms reap grace then tracked background wait',
        }
        (resources / 'embedding.json').write_text(json.dumps(embedding, ensure_ascii=False, indent=2) + '\n')
        # Inside out; no sandbox/inherit/AppleEvents/screen-capture/AX entitlements.
        run(['codesign', '--force', '--sign', '-', '--identifier', 'com.uipilot.launcher', '--timestamp=none', app], env=env)
        run(['codesign', '--verify', '--deep', '--strict', app], env=env)
        run(['node', 'scripts/verify-macos-bundle.mjs', app], env=env)
        host_signing = signing(app, env)
        if host_signing['identifier'] != 'com.uipilot.launcher' or host_signing['entitlements']:
            raise ValueError('Unexpected host signature/entitlements')
        info = plistlib.loads((contents / 'Info.plist').read_bytes())
        executable = contents / 'MacOS' / info['CFBundleExecutable']
        if info['CFBundleIdentifier'] != 'com.uipilot.launcher' or info['LSMinimumSystemVersion'] != '15.7.4':
            raise ValueError('Unexpected app identity/deployment target')
        if info.get('CFBundleName') != product_name or info.get('CFBundleDisplayName') != product_name:
            raise ValueError('Unexpected G0 bundle display name')
        binaries = [executable, helper]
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
        (stage / 'build.log').write_text(log + '\n')
        (stage / 'README.txt').write_text(
            'UiPilot G0 internal native validator — INTERNAL ONLY; no public redistribution\n\n'
            f'Open {bundle_name} from Finder. It opens the dedicated G0 page.\n'
            'First human test: click “1. 被动握手” once. Observe trusted, child_exit and whether any extra GUI/prompt appears.\n'
            'Do not click the capture button until this first observation is confirmed.\n'
            'Only after explicit capture: opaque per-screen overlays intercept input; move probes, drag selects freely, Esc ends.\n'
            'Permissions are never requested automatically. Enable/revoke in System Settings only when the user chooses.\n'
            'TCC responsible identity, overlay hit behavior and joint contract freeze remain g0_pending.\n'
            'The normal screenshot feature/editor is not enabled. No Windows main was merged.\n'
            'Source commit: ' + commit + '\nHost dirty: false\n'
            'See delivery.json for signing, hashes and exact metadata. Provider docs/permission/notices are inside Resources.\n'
        )
        stage.rename(output)
    return delivery

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--provider-package', required=True, type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--check-only', action='store_true')
    args = parser.parse_args()
    if args.check_only:
        manifest = validate_package(args.provider_package)
        print(json.dumps({'verified_manifest_sha256': MANIFEST_SHA256, 'package_version': manifest['package_version'], 'provider_executed': False}))
    else:
        if args.output is None:
            parser.error('--output is required when building')
        result = build(args.provider_package, args.output)
        print(json.dumps({k:result[k] for k in ['app','source_commit','source_dirty','upstream_manifest_sha256','upstream_helper_sha256','embedded_helper_sha256','host_executable_sha256','validation_stage']}, indent=2))

if __name__ == '__main__':
    main()
