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
PACKAGE_PATHS = ('setup.cfg', 'MANIFEST.in')
UNICODE_ATTRIBUTION_PATHS = tuple(
    f'rust/userio-core/tests/fixtures/unicode-15.0.0/{name}'
    for name in ('CaseFolding.txt', 'LICENSE', 'PROVENANCE.md', 'CaseFolding.part2.txt', 'CaseFolding.part3.txt')
)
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
            paths = [*runtime_release._REQUIRED_PATHS, *CRATE_PATHS, *PACKAGE_PATHS, MARKER,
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
            with patch.object(container_release, 'ROOT', root):
                container_release.build_context(dest, revision=rev)
            with tarfile.open(dest) as archive:
                names = archive.getnames()
                identity = json.load(archive.extractfile('deploy/containers/release.json'))
                for name in (*CRATE_PATHS, *PACKAGE_PATHS, MARKER):
                    self.assertIn(name, names)
                    self.assertEqual(archive.extractfile(name).read(), ('committed ' + name).encode())
                for name in paths[-3:]:
                    self.assertNotIn(name, names)
            new = runtime_release.build_manifest(root, revision=rev, container_native=True)
            self.assertEqual({e['path']: e['sha256'] for e in new['entries']}[CRATE_PATHS[1]],
                             hashlib.sha256(('committed ' + CRATE_PATHS[1]).encode()).hexdigest())
            self.assertNotIn(CRATE_PATHS[1], {e['path'] for e in host['entries']})
            self.assertEqual(identity['manifest_sha256'], new['manifest_sha256'])

    def test_one_release_wheel_is_installed_and_smoked_in_both_image_layouts(self):
        docker = (ROOT / 'Dockerfile').read_text()
        self.assertEqual(docker.count('AS native-core-wheel'), 1)
        self.assertEqual(docker.count('pip wheel --no-deps --wheel-dir /out/userio-wheel .'), 1)
        self.assertEqual(docker.count('COPY --from=native-core-wheel /out/userio-wheel/'), 2)
        self.assertEqual(docker.count('pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl'), 2)
        self.assertEqual(docker.count('python -I /opt/universal-userio/native-core-source/check_userio_core.py'), 1)
        self.assertEqual(docker.count('python -I /opt/universal-userio/native-core-source/check_installed_native_core.py'), 1)
        self.assertEqual(docker.count('python -I /opt/universal-userio/scripts/check_installed_native_core.py'), 1)
        self.assertIn('FROM python:3.12-slim-trixie AS backend', docker)
        self.assertIn('FROM python:3.12-slim-trixie AS portable-voice', docker)
        self.assertNotIn('lib_userio_core.so /usr/local/lib/', docker)
        self.assertNotIn('USERIO_CORE_READ_VALIDATION=', docker)

    def test_source_package_has_mandatory_locked_abi3_extension(self):
        package = (ROOT / 'pyproject.toml').read_text()
        self.assertIn('"setuptools-rust==1.12.0"', package)
        self.assertIn('[[tool.setuptools-rust.ext-modules]]', package)
        self.assertIn('target = "_userio_core"', package)
        self.assertIn('path = "rust/userio-core-python/Cargo.toml"', package)
        self.assertIn('cargo-manifest-args = ["--locked"]', package)
        self.assertIn('optional = false', package)
        self.assertIn('py_limited_api = cp310', (ROOT / 'setup.cfg').read_text())
        manifest = (ROOT / 'MANIFEST.in').read_text()
        for crate in ('rust/userio-core', 'rust/userio-core-python'):
            self.assertIn(f'include {crate}/Cargo.toml {crate}/Cargo.lock', manifest)
            self.assertIn(f'recursive-include {crate}/src *.rs', manifest)
        self.assertNotIn('target/', manifest)

    def test_portable_context_contains_native_inputs_but_not_build_outputs(self):
        import io
        import voice_container
        with tempfile.TemporaryDirectory() as tmp:
            archive = io.BytesIO()
            files = {'pyproject.toml', 'LICENSE', *PACKAGE_PATHS, *CRATE_PATHS, *UNICODE_ATTRIBUTION_PATHS,
                     'scripts/check_installed_native_core.py', 'rust/userio-core/target/cache',
                     'rust/userio-core/tests/generated.txt', 'rust/unrelated/Cargo.toml'}
            with tarfile.open(fileobj=archive, mode='w') as source:
                for name in sorted(files):
                    data = ('fixture ' + name).encode()
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    source.addfile(info, io.BytesIO(data))
            adapter = b'synthetic adapter'
            dest = Path(tmp) / 'context.tar'
            with patch.object(voice_container.subprocess, 'check_output', return_value=adapter), patch.object(
                    voice_container, 'ADAPTER_SHA', hashlib.sha256(adapter).hexdigest()):
                voice_container.build_context(Path(tmp), 'a' * 40, archive.getvalue(), dest)
            with tarfile.open(dest) as context:
                names = set(context.getnames())
                release = json.load(context.extractfile('deploy/containers/portable-release.json'))
                for name in ('pyproject.toml', 'LICENSE', *PACKAGE_PATHS, *CRATE_PATHS, *UNICODE_ATTRIBUTION_PATHS):
                    self.assertIn(name, names)
                    self.assertEqual(release['dependency_inputs'][name],
                                     hashlib.sha256(('fixture ' + name).encode()).hexdigest())
                self.assertIn('scripts/check_installed_native_core.py', names)
                self.assertNotIn('rust/userio-core/target/cache', names)
                self.assertNotIn('rust/userio-core/tests/generated.txt', names)
                self.assertNotIn('rust/unrelated/Cargo.toml', names)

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
        from tools import select_image_targets
        workflow = (ROOT / ".github/workflows/public-build.yml").read_text()
        self.assertIn("python3 -m tools.select_image_targets", workflow)
        self.assertIn("fromJSON(needs.changes.outputs.targets)", workflow)
        for relative, expected in (
                ("rust/userio-core/src/command.rs", ("backend", "voice", "portable-voice", "native-server")),
                ("rust/userio-core-python/Cargo.lock", ("backend", "voice", "portable-voice")),
                ("rust/userio-core/tests/fixtures/read_contract_v1.json", ()),
                ("rust/userio-core-python/README.md", ())):
            with self.subTest(path=relative):
                self.assertEqual(select_image_targets.select([relative]), expected)

    def test_static_backend_provenance_list_covers_all_compile_sources(self):
        actual = set(git(ROOT, 'ls-files', 'rust/userio-core', 'rust/userio-core-python').splitlines())
        actual = {p for p in actual if runtime_release.native_core_source(p)}
        listed = {p for p in container_release.BACKEND_NATIVE_CORE_HASH_PATHS if p.startswith('rust/')}
        self.assertEqual(actual, listed)


    def test_voice_receive_and_telemost_archive_resume_are_provenance_inputs(self):
        for name in ("voice_incoming_receive.rs", "voice_incoming_receive_tests.rs",
                     "telemost_archive_resume.rs", "telemost_watch_tracks.rs",
                     "telemost_stop_receipt.rs"):
            path = "rust/userio-core/src/" + name
            with self.subTest(path=path):
                self.assertTrue(runtime_release.native_core_source(path))
                self.assertEqual(container_release.BACKEND_NATIVE_CORE_HASH_PATHS.count(path), 1)
                self.assertEqual(container_release.BACKEND_REVISION_ADDED_SOURCES.count(path), 1)

    def test_matrix_inbound_intake_is_revision_added_provenance(self):
        path = "rust/userio-core/src/matrix_inbound_intake.rs"
        self.assertTrue(runtime_release.native_core_source(path))
        self.assertEqual(container_release.BACKEND_NATIVE_CORE_HASH_PATHS.count(path), 1)
        self.assertEqual(container_release.BACKEND_REVISION_ADDED_SOURCES.count(path), 1)

    def test_next_adapter_sources_are_revision_added_provenance(self):
        names = (
            'adapter_read_sdk', 'chatgpt_body_projection', 'dion_history_adapter', 'dion_history_connector_v1',
            'email_read_adapter', 'gmail_poll_adapter', 'mail_read_sdk_bridge',
            'matrix_adapter_core', 'matrix_yandex_adapter_commands', 'max_catalog_projection',
            'native_email_read', 'sms_message_projection', 'read_startup_paths',
            'native_himalaya_read', 'mcp_control', 'sms_gateway_inbound', 'sms_gateway_http_transport',
            'native_himalaya_sender', 'sms_gateway_timestamp',
            'telegram_sdk_read', 'telegram_whatsapp_projection_commands', 'telegram_whatsapp_sdk',
            'telemost_metadata_adapter', 'telemost_metadata_http_bridge', 'telemost_metadata_projection',
            'vk_message_text', 'whatsapp_read_adapter', 'yandex_messenger_adapter_core',
        )
        sources = {'rust/userio-core/src/' + name + '.rs' for name in names}
        self.assertTrue(sources <= set(container_release.BACKEND_NATIVE_CORE_HASH_PATHS))
        self.assertTrue(sources <= set(container_release.BACKEND_REVISION_ADDED_SOURCES))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(sources & set(container_release.backend_recovery_hash_paths('earlier-native', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, *sorted(sources)])):
            self.assertTrue(sources <= set(container_release.backend_recovery_hash_paths('next-native', {})))
        for path in sources:
            self.assertEqual(container_release.backend_source_target(path), '/opt/universal-userio/native-core-source/' + path)

    def test_capability_source_hashes_are_bound_to_revision_presence(self):
        sources = {'rust/userio-core/src/connector_capabilities.rs',
                   'src/universal_userio/connector_capabilities.py'}
        self.assertTrue(sources <= set(container_release.BACKEND_NATIVE_CORE_HASH_PATHS))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(sources & set(container_release.backend_recovery_hash_paths('earlier-native', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER,*sorted(sources)])):
            self.assertTrue(sources <= set(container_release.backend_recovery_hash_paths('new-native', {})))
        with patch.object(container_release, 'output', return_value=''):
            self.assertFalse(sources & set(container_release.backend_recovery_hash_paths(
                'legacy', {'/opt/userio-telegram-qr/server.mjs': 'hash'})))

    def test_poll_sources_are_revision_added_provenance(self):
        contract = 'rust/userio-core/src/poll_contract.rs'
        mapping = 'connectors/telegram-grammers/src/poll.rs'
        sources = {contract, mapping}
        self.assertIn(contract, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertTrue(sources <= set(container_release.BACKEND_SOURCE_HASH_PATHS))
        self.assertTrue(sources <= set(container_release.BACKEND_REVISION_ADDED_SOURCES))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(sources & set(container_release.backend_recovery_hash_paths('before-poll', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, contract])):
            self.assertEqual(sources & set(container_release.backend_recovery_hash_paths('contract-only', {})), {contract})
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, contract, mapping])):
            self.assertTrue(sources <= set(container_release.backend_recovery_hash_paths('poll-mapping', {})))
        self.assertEqual(container_release.backend_source_target(contract),
                         '/opt/universal-userio/native-core-source/' + contract)
        self.assertEqual(container_release.backend_source_target(mapping),
                         '/opt/userio-telegram-grammers/src/poll.rs')

    def test_poll_observation_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/poll_observation.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-observation', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-observation', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_poll_provider_page_sources_are_revision_added_provenance(self):
        names = ('poll_history_page.rs', 'poll_history_page_tests.rs')
        sources = {'rust/userio-core/src/' + name for name in names}
        self.assertTrue(sources <= set(container_release.BACKEND_NATIVE_CORE_HASH_PATHS))
        self.assertTrue(sources <= set(container_release.BACKEND_REVISION_ADDED_SOURCES))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(sources & set(container_release.backend_recovery_hash_paths('before-page', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, *sorted(sources)])):
            self.assertTrue(sources <= set(container_release.backend_recovery_hash_paths('with-page', {})))
        for module in sources:
            self.assertEqual(container_release.backend_source_target(module),
                             '/opt/universal-userio/native-core-source/' + module)

    def test_draft_edit_transition_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/draft_edit_transition.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-draft-edit', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-draft-edit', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_draft_rejection_transition_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/draft_rejection_transition.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-draft-rejection', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-draft-rejection', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_restricted_route_policy_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/restricted_route_policy.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-restricted-gate', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-restricted-gate', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_mcp_search_boundary_recovery_preserves_historical_manifest_membership(self):
        paths = ('rust/userio-core/src/mcp_search_boundary.rs',
                 'rust/userio-core/src/mcp_search_boundary_tests.rs')
        for path in paths:
            self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
            self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
            self.assertTrue(runtime_release.native_core_source(path))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            for relative in (*paths, MARKER):
                file = root / relative
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text('fictional source already present')
            manifest = root / 'scripts/container_release.py'
            manifest.parent.mkdir(exist_ok=True)
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ()')
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'sources existed before hashing')
            old = git(root, 'rev-parse', 'HEAD')
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr(paths))
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'begin hashing unchanged sources')
            new = git(root, 'rev-parse', 'HEAD')
            with patch.object(container_release, 'ROOT', root):
                self.assertFalse(set(paths) & set(container_release.backend_recovery_hash_paths(old, {})))
                self.assertTrue(set(paths) <= set(container_release.backend_recovery_hash_paths(new, {})))
                for path in paths:
                    self.assertEqual(container_release.backend_source_target(path),
                                     '/opt/universal-userio/native-core-source/' + path)

    def test_mcp_read_catalog_historical_source_manifest(self):
        paths = ('rust/userio-core/src/mcp_read_catalog.rs',
                 'rust/userio-core/src/mcp_read_catalog_tests.rs')
        for path in paths:
            self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
            self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
            self.assertTrue(runtime_release.native_core_source(path))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            for relative in (*paths, MARKER):
                file = root / relative
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text('fictional source already present')
            manifest = root / 'scripts/container_release.py'
            manifest.parent.mkdir(exist_ok=True)
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ()')
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'sources before manifest')
            old = git(root, 'rev-parse', 'HEAD')
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr(paths))
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'hash exact existing sources')
            new = git(root, 'rev-parse', 'HEAD')
            with patch.object(container_release, 'ROOT', root):
                self.assertFalse(set(paths) & set(container_release.backend_recovery_hash_paths(old, {})))
                self.assertTrue(set(paths) <= set(container_release.backend_recovery_hash_paths(new, {})))

    def test_mcp_catalog_and_search_recovery_independent_historical_membership(self):
        search = container_release.BACKEND_MCP_SEARCH_HASH_ADDITIONS
        catalog = container_release.BACKEND_MCP_READ_CATALOG_HASH_ADDITIONS
        paths = (*search, *catalog)
        for path in paths:
            self.assertEqual(container_release.BACKEND_NATIVE_CORE_HASH_PATHS.count(path), 1)
            self.assertEqual(container_release.BACKEND_REVISION_ADDED_SOURCES.count(path), 1)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            for relative in (*paths, MARKER):
                file = root / relative
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text('fictional source already present')
            manifest = root / 'scripts/container_release.py'
            manifest.parent.mkdir(exist_ok=True)
            with patch.object(container_release, 'ROOT', root):
                for declared in ((), search, catalog, paths):
                    manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr(tuple(declared)))
                    git(root, 'add', '-A')
                    git(root, 'commit', '-qm', 'historical static membership')
                    rev = git(root, 'rev-parse', 'HEAD')
                    recovered = container_release.backend_recovery_hash_paths(rev, {})
                    self.assertEqual(tuple(p for p in recovered if p in paths), tuple(declared))

    def test_configured_auth_match_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/configured_auth_match.rs'
        self.assertNotIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertNotIn(module, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_RETIRED_NATIVE_CORE_SOURCES)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-configured-auth', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-configured-auth', {}))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('after-relocation', {}))
        self.assertNotIn(module, container_release.backend_recovery_hash_paths(
            'legacy', {'/opt/userio-telegram-qr/server.mjs': 'hash'}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_shared_auth_comparator_provenance_and_historical_test_gates(self):
        module = 'rust/userio-core/src/ascii_compare.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        tests = container_release.BACKEND_AUTH_TEST_HASH_ADDITIONS
        self.assertEqual(len(tests), 4)
        self.assertIn('rust/userio-core/src/login_challenge_plan_tests.rs', tests)
        for test in tests:
            if test.endswith('/login_challenge_plan_tests.rs'):
                self.assertNotIn(test, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
                self.assertIn(test, container_release.BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES)
            elif test.endswith('/anonymous_visitor_plan_tests.rs'):
                self.assertNotIn(test, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
                self.assertIn(test, container_release.BACKEND_RETIRED_VISITOR_PLAN_SOURCES)
            else:
                self.assertIn(test, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
            self.assertTrue(runtime_release.native_core_source(test))
        # Historical files could exist before this manifest began hashing them.
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, *tests])):
            recovered = container_release.backend_recovery_hash_paths('before-compare', {})
            self.assertNotIn(module, recovered)
            for test in tests:
                self.assertNotIn(test, recovered)
        present = '\n'.join([MARKER, module, *tests])
        login_test = 'rust/userio-core/src/login_challenge_plan_tests.rs'
        prior = 'BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr(tuple(t for t in tests if t != login_test))
        current = 'BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr(tuple(tests))
        with patch.object(container_release, 'output', side_effect=[present, prior]):
            recovered = container_release.backend_recovery_hash_paths('after-compare-before-login-test-hash', {})
            self.assertIn(module, recovered)
            self.assertNotIn(login_test, recovered)
            for test in tests:
                if test != login_test:
                    self.assertIn(test, recovered)
        with patch.object(container_release, 'output', side_effect=[present, current]):
            recovered = container_release.backend_recovery_hash_paths('after-login-test-hash', {})
            self.assertIn(module, recovered)
            self.assertNotIn('rust/userio-core/src/configured_auth_match.rs', recovered)
            for test in tests:
                self.assertIn(test, recovered)
                self.assertEqual(container_release.backend_source_target(test),
                                 '/opt/universal-userio/native-core-source/' + test)
        with patch.object(container_release, 'output', side_effect=[present, 'BACKEND_NATIVE_CORE_HASH_PATHS = dynamic()']):
            with self.assertRaises(RuntimeError):
                container_release.backend_recovery_hash_paths('unknown-native-manifest', {})

    def test_login_challenge_test_recovery_uses_historical_declaration(self):
        module = 'rust/userio-core/src/ascii_compare.rs'
        path = 'rust/userio-core/src/login_challenge_plan_tests.rs'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            for relative in (module, path, MARKER):
                file = root / relative
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text('fictional source already present')
            manifest = root / 'scripts/container_release.py'
            manifest.parent.mkdir(exist_ok=True)
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr((module,)))
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'test existed before hashed')
            old = git(root, 'rev-parse', 'HEAD')
            manifest.write_text('BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr((module, path)))
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'begin hashing unchanged test')
            new = git(root, 'rev-parse', 'HEAD')
            with patch.object(container_release, 'ROOT', root):
                self.assertNotIn(path, container_release.backend_recovery_hash_paths(old, {}))
                self.assertIn(path, container_release.backend_recovery_hash_paths(new, {}))

    def test_anonymous_visitor_plan_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/anonymous_visitor_plan.rs'
        self.assertNotIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertNotIn(module, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_RETIRED_VISITOR_PLAN_SOURCES)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-visitor-plan', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-visitor-plan', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_relocated_visitor_paths_keep_exact_historical_order_and_current_absence(self):
        plan, test = container_release.BACKEND_RETIRED_VISITOR_PLAN_SOURCES
        compare = container_release.BACKEND_AUTH_COMPARE_MARKER
        inbound = 'rust/userio-core/src/inbound_auth_contract.rs'
        with patch.object(container_release, 'output', return_value='\n'.join(
                [MARKER, compare, plan, test, inbound])):
            restored = container_release.backend_recovery_hash_paths('historical-visitor', {})
            self.assertEqual(restored[restored.index(compare):restored.index(inbound)+1],
                             (compare, plan, test, inbound))
        with patch.object(container_release, 'output', return_value='\n'.join(
                [MARKER, compare, inbound])):
            current = container_release.backend_recovery_hash_paths('relocated-visitor', {})
            self.assertEqual(current[current.index(compare):current.index(inbound)+1],
                             (compare, inbound))
        self.assertNotIn(plan, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertNotIn(test, container_release.BACKEND_SOURCE_HASH_PATHS)

    def test_inbound_auth_contract_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/inbound_auth_contract.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-inbound-auth', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-inbound-auth', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_login_challenge_plan_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/login_challenge_plan.rs'
        self.assertNotIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertNotIn(module, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-login-challenge', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-login-challenge', {}))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('after-relocation', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_relocated_login_paths_keep_exact_historical_order_and_current_absence(self):
        plan, test = container_release.BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES
        compare = container_release.BACKEND_AUTH_COMPARE_MARKER
        inbound_test = 'rust/userio-core/src/inbound_auth_contract_tests.rs'
        draft = 'rust/userio-core/src/draft_formatting.rs'
        historical = 'BACKEND_NATIVE_CORE_HASH_PATHS = ' + repr((compare, inbound_test, plan, test, draft))
        present = '\n'.join([MARKER, compare, inbound_test, plan, test, draft])
        with patch.object(container_release, 'output', side_effect=[present, historical]):
            restored = container_release.backend_recovery_hash_paths('historical-login', {})
            self.assertEqual(restored[restored.index(inbound_test):restored.index(draft)+1],
                             (inbound_test, plan, test, draft))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, compare, inbound_test, draft])):
            current = container_release.backend_recovery_hash_paths('relocated-login', {})
            self.assertEqual(current[current.index(inbound_test):current.index(draft)+1],
                             (inbound_test, draft))
        self.assertNotIn(plan, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertNotIn(test, container_release.BACKEND_SOURCE_HASH_PATHS)

    def test_attachment_module_recovery_follows_exact_historical_git_tree(self):
        module = 'rust/userio-core/src/attachment_presentation.rs'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')

            def commit(name, paths):
                for relative in paths:
                    path = root / relative
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('fixture ' + relative)
                git(root, 'add', '-A')
                git(root, 'commit', '-qm', name)
                return git(root, 'rev-parse', 'HEAD')

            pre_marker = commit('before native package marker', CRATE_PATHS)
            marker_only = commit('native package before attachment module', [MARKER])
            current = commit('native package with attachment module', [module])
            with patch.object(container_release, 'ROOT', root):
                old_paths = container_release.backend_recovery_hash_paths(pre_marker, {})
                historical_paths = container_release.backend_recovery_hash_paths(marker_only, {})
                current_paths = container_release.backend_recovery_hash_paths(current, {})
                legacy_paths = container_release.backend_recovery_hash_paths(
                    current, {'/opt/userio-telegram-qr/server.mjs':'fixture-hash'})
            self.assertNotIn(module, old_paths)
            self.assertNotIn(module, historical_paths)
            self.assertTrue(set((*CRATE_PATHS, MARKER)) <= set(historical_paths))
            self.assertIn(module, current_paths)
            self.assertNotIn(module, legacy_paths)
            self.assertIn(module, container_release.BACKEND_SOURCE_HASH_PATHS)

    def test_group_receipt_sources_are_revision_added_provenance(self):
        added = {'rust/userio-core/src/group_create_receipt.rs',
                 'src/universal_userio/group_create_receipt.py'}
        self.assertTrue(added <= set(container_release.BACKEND_SOURCE_HASH_PATHS))
        self.assertTrue(added <= set(container_release.BACKEND_REVISION_ADDED_SOURCES))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(added & set(container_release.backend_recovery_hash_paths('before-group', {})))
        present = '\n'.join([MARKER, *sorted(added)])
        with patch.object(container_release, 'output', return_value=present):
            self.assertTrue(added <= set(container_release.backend_recovery_hash_paths('with-group', {})))

    def test_mcp_compaction_provenance_follows_revision_presence(self):
        module = 'rust/userio-core/src/mcp_compaction.rs'
        self.assertIn(module, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(module, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(runtime_release.native_core_source(module))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(module, container_release.backend_recovery_hash_paths('before-mcp-compaction', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertIn(module, container_release.backend_recovery_hash_paths('with-mcp-compaction', {}))
        self.assertEqual(container_release.backend_source_target(module),
                         '/opt/universal-userio/native-core-source/' + module)

    def test_member_readback_sources_are_revision_added_provenance(self):
        added = {'rust/userio-core/src/telegram_member_readback.rs',
                 'src/universal_userio/telegram_member_readback.py'}
        self.assertTrue(added <= set(container_release.BACKEND_SOURCE_HASH_PATHS))
        self.assertTrue(added <= set(container_release.BACKEND_REVISION_ADDED_SOURCES))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(added & set(container_release.backend_recovery_hash_paths('before-member', {})))
        present = '\n'.join([MARKER, *sorted(added)])
        with patch.object(container_release, 'output', return_value=present):
            self.assertTrue(added <= set(container_release.backend_recovery_hash_paths('with-member', {})))

    def test_message_projection_source_is_revision_added_provenance(self):
        path = 'rust/userio-core-python/src/message_projection.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-message', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-message', {}))

    def test_live_history_header_source_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/live_history_header.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-live-header', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-live-header', {}))

    def test_live_history_identity_plan_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/live_history_identity_plan.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(container_release.backend_source_target(path).startswith('/opt/universal-userio/native-core-source/'))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-live-identity-plan', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-live-identity-plan', {}))

    def test_guarded_delivery_resolution_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/guarded_delivery_resolution.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(container_release.backend_source_target(path).startswith('/opt/universal-userio/native-core-source/'))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-guarded-delivery-resolution', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-guarded-delivery-resolution', {}))

    def test_search_presentation_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/search_presentation.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertTrue(container_release.backend_source_target(path).startswith('/opt/universal-userio/native-core-source/'))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-search-presentation', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, path])):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-search-presentation', {}))

    def test_search_hit_score_html_and_provider_are_revision_added_provenance(self):
        for name in ('search_hit_projection', 'search_score', 'search_fuzzy_rank', 'search_fuzzy_coordinator', 'search_html_text', 'search_html_lexer', 'search_provider_link'):
            with self.subTest(name=name):
                path = f'rust/userio-core/src/{name}.rs'
                self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
                self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
                self.assertTrue(container_release.backend_source_target(path).startswith('/opt/universal-userio/native-core-source/'))
                with patch.object(container_release, 'output', return_value=MARKER):
                    self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-search-hit', {}))
                with patch.object(container_release, 'output', return_value='\n'.join([MARKER, path])):
                    self.assertIn(path, container_release.backend_recovery_hash_paths('with-search-hit', {}))

    def test_connector_button_prepare_is_revision_added_provenance(self):
        path = 'connectors/telegram-grammers/src/button_prepare.rs'
        self.assertIn(path, container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        self.assertEqual(container_release.backend_source_target(path),
                         '/opt/userio-telegram-grammers/src/button_prepare.rs')
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-button-prepare', {}))
        present = '\n'.join([MARKER, path])
        before_manifest = "BACKEND_SOURCE_HASH_PATHS = tuple('connectors/telegram-grammers/' + f for f in ('Cargo.toml',))"
        after_manifest = "BACKEND_SOURCE_HASH_PATHS = tuple('connectors/telegram-grammers/' + f for f in ('Cargo.toml', 'src/button_prepare.rs'))"
        with patch.object(container_release, 'output', side_effect=[present, before_manifest]):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('existing-but-unhashed', {}))
        with patch.object(container_release, 'output', side_effect=[present, after_manifest]):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-button-prepare', {}))
        with patch.object(container_release, 'output', side_effect=[present, 'BACKEND_SOURCE_HASH_PATHS = dynamic()']):
            with self.assertRaises(RuntimeError):
                container_release.backend_recovery_hash_paths('unknown-manifest', {})
        self.assertNotIn(path, container_release.backend_recovery_hash_paths(
            'legacy', {'/opt/userio-telegram-qr/server.mjs': 'fixture'}))

    def test_button_prepare_recovery_uses_historical_manifest_not_file_presence(self):
        path = 'connectors/telegram-grammers/src/button_prepare.rs'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')
            (root / path).parent.mkdir(parents=True)
            (root / path).write_text('fictional source already present')
            manifest = root / 'scripts/container_release.py'
            manifest.parent.mkdir()
            manifest.write_text("BACKEND_SOURCE_HASH_PATHS = tuple('connectors/telegram-grammers/' + f for f in ('Cargo.toml',))")
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'existing source before hashed')
            old = git(root, 'rev-parse', 'HEAD')
            manifest.write_text("BACKEND_SOURCE_HASH_PATHS = tuple('connectors/telegram-grammers/' + f for f in ('Cargo.toml', 'src/button_prepare.rs'))")
            git(root, 'add', '-A')
            git(root, 'commit', '-qm', 'begin hashing unchanged source')
            new = git(root, 'rev-parse', 'HEAD')
            with patch.object(container_release, 'ROOT', root):
                self.assertNotIn(path, container_release.backend_recovery_hash_paths(old, {}))
                self.assertIn(path, container_release.backend_recovery_hash_paths(new, {}))

    def test_search_hit_composition_source_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/search_hit_composition.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-search-composition', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-search-composition', {}))

    def test_search_normalized_terms_source_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/search_normalized_terms.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-search-terms', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-search-terms', {}))

    def test_raw_normalizer_and_unicode_attribution_are_revision_added_sources(self):
        import configparser
        config = configparser.ConfigParser()
        config.read(ROOT / 'setup.cfg')
        self.assertEqual(config['metadata']['license_files'].split(),
                         ['LICENSE', UNICODE_ATTRIBUTION_PATHS[1]])
        manifest = (ROOT / 'MANIFEST.in').read_text()
        for path in ('LICENSE', *UNICODE_ATTRIBUTION_PATHS, 'tests/test_rust_search_raw_normalize_reference.py'):
            self.assertIn(f'include {path}', manifest)
        docker = (ROOT / 'Dockerfile').read_text()
        self.assertIn('COPY pyproject.toml setup.cfg MANIFEST.in LICENSE /build/', docker)
        self.assertIn('COPY rust/userio-core/tests/fixtures/unicode-15.0.0 /build/rust/userio-core/tests/fixtures/unicode-15.0.0', docker)
        self.assertIn('/opt/universal-userio/native-core-source/rust/userio-core/tests/fixtures/unicode-15.0.0', docker)
        for path in ('rust/userio-core/src/search_casefold_table.rs',
                     'rust/userio-core/src/search_casefold_table_part1.rs',
                     'rust/userio-core/src/search_casefold_table_part2.rs',
                     'rust/userio-core/src/search_casefold_table_part3.rs',
                     'rust/userio-core/src/search_raw_normalize.rs', *UNICODE_ATTRIBUTION_PATHS):
            self.assertTrue(runtime_release.native_core_source(path))
            self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
            self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
            with patch.object(container_release, 'output', return_value=MARKER):
                self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-unicode15', {}))
            with patch.object(container_release, 'output', return_value='\n'.join([MARKER, path])):
                self.assertIn(path, container_release.backend_recovery_hash_paths('with-unicode15', {}))

    def test_split_unicode_source_recovers_old_and_new_revision_hash_sets(self):
        original = ('rust/userio-core/src/search_casefold_table.rs',
                    UNICODE_ATTRIBUTION_PATHS[0])
        parts = (
            *(f'rust/userio-core/src/search_casefold_table_part{i}.rs' for i in range(1, 4)),
            *UNICODE_ATTRIBUTION_PATHS[3:],
        )
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, *original])):
            old = container_release.backend_recovery_hash_paths('before-split', {})
        self.assertTrue(set(original) <= set(old))
        self.assertFalse(set(parts) & set(old))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, *original, *parts])):
            new = container_release.backend_recovery_hash_paths('after-split', {})
        self.assertTrue(set((*original, *parts)) <= set(new))
        for path in parts:
            self.assertIn(path, container_release.BACKEND_SOURCE_HASH_PATHS)
            self.assertEqual(container_release.backend_source_target(path),
                             '/opt/universal-userio/native-core-source/' + path)

    def test_search_lexical_tail_source_is_revision_added_provenance(self):
        path = 'rust/userio-core/src/search_lexical_tail.rs'
        self.assertIn(path, container_release.BACKEND_NATIVE_CORE_HASH_PATHS)
        self.assertIn(path, container_release.BACKEND_REVISION_ADDED_SOURCES)
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertNotIn(path, container_release.backend_recovery_hash_paths('before-search-lexical-tail', {}))
        present = '\n'.join([MARKER, path])
        with patch.object(container_release, 'output', return_value=present):
            self.assertIn(path, container_release.backend_recovery_hash_paths('with-search-lexical-tail', {}))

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

    def test_question_provenance_requires_its_own_immutable_revision(self):
        new_core = 'rust/userio-core/src/question_acquire.rs'
        adapters = ('src/universal_userio/question_coordination.py',
                    'src/universal_userio/question_runtime.py')
        paths = {new_core, *adapters}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')

            def commit(names, label):
                for name in names:
                    path = root / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('committed ' + name)
                git(root, 'add', '-A')
                git(root, 'commit', '-qm', label)
                return git(root, 'rev-parse', 'HEAD')

            prior = commit((*CRATE_PATHS, MARKER, *adapters), 'old native package with Python questions')
            current = commit((new_core,), 'selected native question core')
            with patch.object(container_release, 'ROOT', root):
                old_paths = set(container_release.backend_recovery_hash_paths(prior, {}))
                new_paths = set(container_release.backend_recovery_hash_paths(current, {}))
                self.assertTrue(set((*CRATE_PATHS, MARKER)) <= old_paths)
                self.assertFalse(paths & old_paths)
                self.assertTrue(paths <= new_paths)
                legacy_paths = set(container_release.backend_recovery_hash_paths(
                    current, {'/opt/userio-telegram-qr/server.mjs': 'old'}))
                self.assertFalse(paths & legacy_paths)
            self.assertTrue(paths <= set(container_release.BACKEND_SOURCE_HASH_PATHS))



    def test_linked_native_sources_recover_only_after_their_revision_addition(self):
        additions = tuple("rust/userio-core/src/" + name + ".rs" for name in
                          ("archive_wav", "contact_projection", "scheduling", "limits"))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            root.mkdir()
            git(root, "init", "-q", "-b", "main")
            git(root, "config", "user.email", "fixture@example.invalid")
            git(root, "config", "user.name", "Fixture")

            def commit(paths, name):
                for relative in paths:
                    path = root / relative
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text("committed " + relative)
                git(root, "add", "-A")
                git(root, "commit", "-qm", name)
                return git(root, "rev-parse", "HEAD")

            marker_only = commit((*CRATE_PATHS, MARKER), "original native package")
            partial = commit(additions[:1], "first linked source")
            complete = commit(additions[1:], "remaining linked sources")
            with patch.object(container_release, "ROOT", root):
                old_paths = set(container_release.backend_recovery_hash_paths(marker_only, {}))
                partial_paths = set(container_release.backend_recovery_hash_paths(partial, {}))
                new_paths = set(container_release.backend_recovery_hash_paths(complete, {}))
                self.assertTrue(set((*CRATE_PATHS, MARKER)) <= old_paths)
                self.assertFalse(set(additions) & old_paths)
                self.assertEqual(set(additions) & partial_paths, {additions[0]})
                self.assertEqual(set(additions) & new_paths, set(additions))
                legacy_paths = set(container_release.backend_recovery_hash_paths(
                    complete, {"/opt/userio-telegram-qr/server.mjs": "old"}))
                self.assertFalse(set((*additions, *CRATE_PATHS, MARKER)) & legacy_paths)

    def test_delivery_and_formatting_provenance_preserves_marker_only_history(self):
        draft = 'rust/userio-core/src/draft_formatting.rs'
        delivery = 'rust/userio-core/src/delivery_presentation.rs'
        draft_adapters = {'src/universal_userio/account_operations.py', 'src/universal_userio/draft_formatting.py'}
        delivery_adapter = 'src/universal_userio/delivery_receipt.py'
        additions = {draft, delivery, delivery_adapter, *draft_adapters}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'repo'
            root.mkdir()
            git(root, 'init', '-q', '-b', 'main')
            git(root, 'config', 'user.email', 'fixture@example.invalid')
            git(root, 'config', 'user.name', 'Fixture')

            def commit(paths, name):
                for relative in paths:
                    path = root / relative
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('committed ' + relative)
                git(root, 'add', '-A')
                git(root, 'commit', '-qm', name)
                return git(root, 'rev-parse', 'HEAD')

            prior = commit((*CRATE_PATHS, MARKER, *draft_adapters, delivery_adapter), 'old native package')
            draft_only = commit((draft,), 'formatting module')
            current = commit((delivery,), 'delivery module')
            with patch.object(container_release, 'ROOT', root):
                old_paths = set(container_release.backend_recovery_hash_paths(prior, {}))
                partial_paths = set(container_release.backend_recovery_hash_paths(draft_only, {}))
                new_paths = set(container_release.backend_recovery_hash_paths(current, {}))
                self.assertTrue(set((*CRATE_PATHS, MARKER)) <= old_paths)
                self.assertFalse(additions & old_paths)
                self.assertEqual(additions & partial_paths, {draft, *draft_adapters})
                self.assertTrue(additions <= new_paths)
                legacy = set(container_release.backend_recovery_hash_paths(current, {'/opt/userio-telegram-qr/server.mjs': 'fixture'}))
                self.assertFalse(additions & legacy)


    def test_mail_display_sources_require_their_own_revision(self):
        module = 'rust/userio-core/src/mail_display.rs'
        adapters = {'src/universal_userio/channels/gmail.py', 'src/universal_userio/gmail_ingress.py'}
        self.assertTrue({module, *adapters} <= set(container_release.BACKEND_SOURCE_HASH_PATHS))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse({module, *adapters} & set(container_release.backend_recovery_hash_paths('old-native', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertTrue({module, *adapters} <= set(container_release.backend_recovery_hash_paths('new-native', {})))
        with patch.object(container_release, 'output', return_value=''):
            self.assertFalse({module, *adapters} & set(container_release.backend_recovery_hash_paths(
                'legacy', {'/opt/userio-telegram-qr/server.mjs':'fixture'})))

    def test_fts_and_archive_timeline_require_exact_introducing_revision(self):
        fixture = 'rust/userio-core/tests/fixtures/search_fts_terms_v1.json'
        search = 'src/universal_userio/search.py'
        timeline = 'rust/userio-core/src/archive_timeline.rs'
        sources = set(container_release.BACKEND_SOURCE_HASH_PATHS)
        self.assertTrue({search, timeline} <= sources)
        self.assertNotIn(fixture, sources)
        # Search existed earlier; its new fixture is a revision marker only.
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse({search, timeline} & set(container_release.backend_recovery_hash_paths('old', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, fixture])):
            self.assertIn(search, container_release.backend_recovery_hash_paths('fts', {}))
            self.assertNotIn(timeline, container_release.backend_recovery_hash_paths('fts', {}))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, fixture, timeline])):
            self.assertTrue({search, timeline} <= set(container_release.backend_recovery_hash_paths('both', {})))
            self.assertNotIn(fixture, container_release.backend_recovery_hash_paths('both', {}))
        self.assertFalse({search, timeline} & set(container_release.backend_recovery_hash_paths(
            'legacy', {'/opt/userio-telegram-qr/server.mjs': 'fixture'})))

    def test_semantic_chunk_hashes_require_own_revision(self):
        module = 'rust/userio-core/src/semantic_chunk.rs'
        caller = 'src/universal_userio/semantic_index.py'
        paths = {module, caller}
        self.assertTrue(paths <= set(container_release.BACKEND_SOURCE_HASH_PATHS))
        with patch.object(container_release, 'output', return_value=MARKER):
            self.assertFalse(paths & set(container_release.backend_recovery_hash_paths('prior', {})))
        with patch.object(container_release, 'output', return_value='\n'.join([MARKER, module])):
            self.assertTrue(paths <= set(container_release.backend_recovery_hash_paths('new', {})))
        self.assertFalse(paths & set(container_release.backend_recovery_hash_paths(
            'legacy', {'/opt/userio-telegram-qr/server.mjs': 'fixture'})))



if __name__ == '__main__':
    unittest.main()
