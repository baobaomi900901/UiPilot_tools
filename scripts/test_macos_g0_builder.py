import importlib.util
import json
import shutil
import tempfile
import unittest
from unittest import mock
from pathlib import Path

spec = importlib.util.spec_from_file_location('g0_builder', Path(__file__).with_name('build-macos-g0-validator.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class BuilderBoundaryTests(unittest.TestCase):
    base_version = '0.1.0-g0.3.1'

    def package(self, root, version=base_version):
        for name, content in [('bin/mac-acc-provider', b'fake-not-executable'), ('contracts/schema.json', b'{}')]:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        names = ['bin/mac-acc-provider', 'contracts/schema.json']
        manifest = {'package_version': version,
                    'redistribution': 'uipilot_internal_only', 'candidate_contract': 'g0-candidate-1',
                    'binary': {'sha256': module.sha(root / 'bin/mac-acc-provider')},
                    'features': {'screenshot_probe_v1': {'validation_stage': 'g0_pending'}},
                    'files': {n: module.sha(root / n) for n in names},
                    'file_sizes': {n: (root / n).stat().st_size for n in names}}
        (root / 'manifest.json').write_text(json.dumps(manifest))
        (root / 'SHA256SUMS').write_text(''.join(module.sha(root / n) + '  ' + n + '\n' for n in names + ['manifest.json']))
        return module.sha(root / 'manifest.json')

    def test_packaging_rejects_fixture_and_waits_for_candidate2_pin(self):
        for env in ({'UIPILOT_G0_CANDIDATE2_DIR': '/fixture'}, {'UIPILOT_G0_CANDIDATE2_DIR': '/fixture', 'UIPILOT_G0_PROVIDER_PACKAGE': '/package'}):
            with self.subTest(env=env), mock.patch.dict(module.os.environ, env, clear=True), mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
                with self.assertRaisesRegex(ValueError, 'fixture input'):
                    module.build(Path('/package'), Path('/output'))
        with mock.patch.dict(module.os.environ, {}, clear=True), mock.patch.object(module, 'CANDIDATE2_MANIFEST_PINS', set()), mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
            with self.assertRaisesRegex(ValueError, 'manifest pin'):
                module.build(Path('/package'), Path('/output'))

    def test_comparison_package_requires_pin_and_exact_inventory(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / 'bin/mac-acc-app-hit-compare'
            binary.parent.mkdir(); binary.write_bytes(b'fake')
            name = 'bin/mac-acc-app-hit-compare'
            digest = module.sha(binary)
            manifest = {'experiment_revision':'app-hit-comparison-1', 'comparison_only':True,
                'publish_allowed':False, 'redistribution':'uipilot_internal_only',
                'binary':{'identifier':'dev.macacc.app-hit-compare','sha256':digest},
                'files':{name:digest}, 'file_sizes':{name:4}}
            (root/'manifest.json').write_text(json.dumps(manifest))
            pin = module.sha(root/'manifest.json')
            (root/'SHA256SUMS').write_text(f'{digest}  {name}\n{pin}  manifest.json\n')
            with mock.patch.object(module, 'COMPARISON_MANIFEST_PINS', set()):
                with self.assertRaisesRegex(ValueError, 'Unreviewed'): module.validate_comparison_package(root)
            with mock.patch.object(module, 'COMPARISON_MANIFEST_PINS', {pin}):
                self.assertEqual(module.validate_comparison_package(root), manifest)
                binary.write_bytes(b'changed')
                with self.assertRaisesRegex(ValueError, 'mismatch'): module.validate_comparison_package(root)

    def test_full_inventory_validates_without_any_process(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            digest = self.package(root)
            with mock.patch.object(module, 'MANIFEST_PINS', {self.base_version: digest}), mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
                self.assertEqual(module.validate_package(root)['candidate_contract'], 'g0-candidate-1')

    def test_modified_missing_extra_symlink_and_checksum_files_are_rejected(self):
        for mutation in ['modified', 'missing', 'extra', 'symlink', 'checksum', 'checksum_symlink']:
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                digest = self.package(root)
                target = root / 'bin/mac-acc-provider'
                if mutation == 'modified': target.write_bytes(b'corrupt')
                if mutation == 'missing': target.unlink()
                if mutation == 'extra': (root / 'extra').write_bytes(b'')
                if mutation == 'symlink':
                    target.unlink()
                    target.symlink_to(root / 'contracts/schema.json')
                if mutation == 'checksum': (root / 'SHA256SUMS').write_text('')
                if mutation == 'checksum_symlink':
                    sums = root / 'SHA256SUMS'
                    sums.unlink()
                    sums.symlink_to(root / 'manifest.json')
                with mock.patch.object(module, 'MANIFEST_PINS', {self.base_version: digest}), mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
                    with self.assertRaises(ValueError): module.validate_package(root)

    def test_hash_for_another_known_version_is_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            digest = self.package(root)
            with mock.patch.object(module, 'MANIFEST_PINS', {module.DIAGNOSTIC_VERSION: digest}):
                with self.assertRaisesRegex(ValueError, 'version'):
                    module.validate_package(root)

    def test_diagnostic_versions_require_their_pinned_schema(self):
        for version in module.DIAGNOSTIC_SCHEMA_PINS:
            if version == module.CANDIDATE2_VERSION: continue
            with self.subTest(version=version), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                digest = self.package(root, version)
                with mock.patch.object(module, 'MANIFEST_PINS', {version: digest}):
                    with self.assertRaisesRegex(ValueError, 'diagnostics schema'):
                        module.validate_package(root)

    def test_wrong_manifest_fails_before_any_process_or_copy(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'manifest.json').write_text('{}')
            with mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
                with self.assertRaisesRegex(ValueError, 'Unreviewed'):
                    module.validate_package(root)

    def test_real_candidate2_inventory_and_mixed_contract_rejection(self):
        source = Path('/Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.4.0-internal.1-candidate')
        if not source.is_dir():
            self.skipTest('candidate-2 delivery not available')
        manifest = module.validate_package(source)
        self.assertEqual(manifest['candidate_contract'], 'g0-candidate-2')
        self.assertEqual(manifest['binary']['sha256'], module.CANDIDATE2_HELPER_SHA)
        with mock.patch.object(module, 'CANDIDATE2_HELPER_SHA', '0' * 64):
            with self.assertRaisesRegex(ValueError, 'metadata mismatch'):
                module.validate_package(source)
        with mock.patch.object(module, 'CANDIDATE2_MANIFEST_PINS', set()), mock.patch.object(module, 'run', side_effect=AssertionError('no process')):
            with self.assertRaisesRegex(ValueError, 'manifest pin'):
                module.build(source, Path('/unused'))

    def test_candidate2_rejects_mixed_or_changed_contract_and_helper(self):
        source = Path('/Users/mobytang/Documents/RengarTang/code/mac_acc/dist/mac-acc-provider-0.1.0-g0.4.0-internal.1-candidate')
        if not source.is_dir(): self.skipTest('candidate-2 delivery not available')
        for name in ('contracts/g0-candidate-2/screenshot.schema.json', 'bin/mac-acc-provider'):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temp:
                root = Path(temp) / 'package'
                shutil.copytree(source, root)
                with (root / name).open('ab') as output: output.write(b'x')
                with self.assertRaisesRegex(ValueError, 'Provider file mismatch'):
                    module.validate_package(root)

    def test_missing_package_is_a_hard_failure(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaises(FileNotFoundError):
                module.validate_package(Path(temp) / 'missing')
