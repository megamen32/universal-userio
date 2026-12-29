"""Private ABI3 image packaging contract; entirely synthetic, no Docker/network."""
import hashlib
import runpy
import types
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from scripts import container_release, runtime_release

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
MARKER = 'deploy/containers/check_userio_core.py'
CRATE_PATHS = ('rust/userio-core/Cargo.toml', 'rust/userio-core/Cargo.lock',
               'rust/userio-core/src/lib.rs',
               'rust/userio-core-python/Cargo.toml', 'rust/userio-core-python/Cargo.lock',
               'rust/userio-core-python/src/lib.rs')


def git(root, *args):
    return subprocess.check_output(['git', '-C', str(root), *args], text=True).strip()


class CoreContainerPackaging(unittest.TestCase):
    def test_pinned_context_and_container_manifest_include_only_native_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            paths = [*runtime_release._REQUIRED_PATHS, *CRATE_PATHS, MARKER,
                     'src/universal_userio/service.py', 'rust/userio-core/target/cache',
                     'rust/userio-core/tests/fixture.txt', 'rust/unrelated/Cargo.toml']
            for name in paths:
                p = root / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('committed ' + name)
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'fixture')
            rev = git(root, 'rev-parse', 'HEAD')
            git(root, 'update-ref', 'refs/remotes/origin/main', rev)
            (root / CRATE_PATHS[1]).write_text('dirty')
            host = runtime_release.build_manifest(root, revision=rev)
            dest = Path(tmp) / 'context.tar'
            with patch.object(container_release, 'ROOT', root), patch.object(
                    container_release, '_dispatcher_input', lambda: (b'fixture', 'fixture-sha')):
                container_release.build_context(dest, revision=rev)
            with tarfile.open(dest) as archive:
                names = archive.getnames()
                identity = json.load(archive.extractfile('deploy/containers/release.json'))
                for name in (*CRATE_PATHS, MARKER):
                    self.assertIn(name, names)
                    self.assertEqual(archive.extractfile(name).read(), ('committed ' + name).encode())
                for name in paths[-3:]:
                    self.assertNotIn(name, names)
            new = runtime_release.build_manifest(root, revision=rev, container_native=True)
            self.assertEqual({e['path']: e['sha256'] for e in new['entries']}[CRATE_PATHS[1]],
                             hashlib.sha256(('committed ' + CRATE_PATHS[1]).encode()).hexdigest())
            self.assertNotIn(CRATE_PATHS[1], {e['path'] for e in host['entries']})
            self.assertEqual(identity['manifest_sha256'], new['manifest_sha256'])

    def test_one_release_artifact_is_installed_and_smoked_in_backend(self):
        docker = (ROOT / 'Dockerfile').read_text()
        self.assertEqual(docker.count('cargo build --release --locked --manifest-path /build/rust/userio-core-python/Cargo.toml'), 1)
        self.assertEqual(docker.count('/usr/local/lib/python3.12/site-packages/_userio_core.abi3.so'), 1)
        self.assertIn('RUN python -I /opt/universal-userio/native-core-source/check_userio_core.py', docker)
        self.assertNotIn('USERIO_CORE_READ_VALIDATION=rust', docker)
        self.assertIn('PYO3_NO_PYTHON=1 PYO3_BUILD_EXTENSION_MODULE=1', docker)

    def test_smoke_checks_installed_module_and_both_reference_outcomes(self):
        checker = runpy.run_path(str(ROOT / MARKER))['check']
        with tempfile.TemporaryDirectory() as tmp:
            artifact = Path(tmp) / '_userio_core.abi3.so'
            artifact.write_bytes(b'synthetic')
            requests = []
            def evaluator(raw):
                request = json.loads(raw)
                requests.append(request)
                return json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': True,
                                   'result': {'valid': 'chat' in request['input']['result']}}).encode()
            module = types.SimpleNamespace(__file__=str(artifact), evaluate=evaluator)
            with patch.dict(sys.modules, {'_userio_core': module}), patch('sysconfig.get_path', return_value=tmp):
                self.assertEqual(checker(), {'native_core_abi3_sha256': hashlib.sha256(b'synthetic').hexdigest()})
                self.assertEqual(len(requests), 2)
                module.evaluate = lambda raw: evaluator(raw).replace(b'false', b'true')
                with self.assertRaises(RuntimeError):
                    checker()
                module.__file__ = str(Path(tmp) / 'wrong.so')
                with self.assertRaises(RuntimeError):
                    checker()

    def test_image_selector_runs_for_native_compile_inputs_not_reference_fixtures(self):
        workflow = (ROOT / '.github/workflows/public-build.yml').read_text()
        block = workflow.split('          images=true\n', 1)[1].split('\n  image:', 1)[0].strip('\n')
        script = 'images=true\n' + '\n'.join(line.removeprefix('          ') for line in block.splitlines())
        for relative, expected in (
                ('rust/userio-core/src/command.rs', 'true'),
                ('rust/userio-core-python/Cargo.lock', 'true'),
                ('rust/userio-core/tests/fixtures/read_contract_v1.json', 'false'),
                ('rust/userio-core-python/README.md', 'false')):
            with self.subTest(path=relative), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp) / 'repo'
                root.mkdir()
                git(root, 'init', '-q', '-b', 'main')
                git(root, 'config', 'user.email', 'fixture@example.invalid')
                git(root, 'config', 'user.name', 'Fixture')
                file = root / relative
                file.parent.mkdir(parents=True)
                file.write_text('before')
                git(root, 'add', '-A')
                git(root, 'commit', '-qm', 'base')
                base = git(root, 'rev-parse', 'HEAD')
                file.write_text('after')
                git(root, 'commit', '-qam', 'change')
                out = Path(tmp) / 'output'
                subprocess.run(['bash', '-euc', script], cwd=root,
                               env={**os.environ, 'BASE': base, 'GITHUB_OUTPUT': str(out)}, check=True)
                self.assertEqual(out.read_text().strip(), 'images=' + expected)

    def test_static_backend_provenance_list_covers_all_compile_sources(self):
        actual = set(git(ROOT, 'ls-files', 'rust/userio-core', 'rust/userio-core-python').splitlines())
        actual = {p for p in actual if runtime_release.native_core_source(p)}
        listed = {p for p in container_release.BACKEND_NATIVE_CORE_HASH_PATHS if p.startswith('rust/')}
        self.assertEqual(actual, listed)


    def test_recovery_selection_requires_new_packaging_marker_not_old_rust_source(self):
        self.assertIn(MARKER, container_release.BACKEND_SOURCE_HASH_PATHS)
        for path in CRATE_PATHS:
            self.assertIn(path, container_release.BACKEND_SOURCE_HASH_PATHS)
            self.assertTrue(container_release.backend_source_target(path).startswith('/opt/universal-userio/native-core-source/'))
        with patch.object(container_release, 'output', return_value=''):
            self.assertFalse(set((*CRATE_PATHS, MARKER)) & set(container_release.backend_recovery_hash_paths('old', {})))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertTrue(set((*CRATE_PATHS, MARKER)) <= set(container_release.backend_recovery_hash_paths('new', {})))
        with patch.object(container_release, 'output', return_value=''):
            self.assertFalse(set((*CRATE_PATHS, MARKER)) & set(container_release.backend_recovery_hash_paths('legacy', {'/opt/userio-telegram-qr/server.mjs': 'hash'})))


if __name__ == '__main__':
    unittest.main()
