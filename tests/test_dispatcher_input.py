"""Synthetic fixtures only: private source is never fetched, read or executed."""
from __future__ import annotations

import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import stat
import tarfile
import tempfile
import types
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
from dispatcher_input import read_pinned_dispatcher, verify_runtime_dispatcher


def release_module():
    spec = importlib.util.spec_from_file_location('dispatcher_release_fixture', ROOT / 'scripts/container_release.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


REVISION = 'c' * 40
PAYLOAD = b'# synthetic dispatcher fixture, not proprietary code\n'
SHA = hashlib.sha256(PAYLOAD).hexdigest()
MEMBER = 'deploy/containers/external/userio_hermes_dispatcher.py'


class DispatcherInputTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.artifact = self.root / 'fixture.py'
        self.artifact.write_bytes(PAYLOAD)

    def test_exact_pins_returns_metadata_without_source(self):
        data, receipt = read_pinned_dispatcher(self.artifact, REVISION, SHA)
        self.assertEqual(data, PAYLOAD)
        self.assertEqual(receipt, {'repository': 'megamen32/hermes-unified-inbox',
                                   'source_path': 'scripts/userio_hermes_dispatcher.py',
                                   'revision': REVISION, 'sha256': SHA, 'size': len(PAYLOAD)})
        self.assertEqual(verify_runtime_dispatcher(self.artifact, REVISION, SHA), receipt)
        self.assertNotIn(PAYLOAD.decode(), json.dumps(receipt))

    def test_symbolic_revision_malformed_digest_and_wrong_digest_refused(self):
        for revision, digest in [('main', SHA), (REVISION, 'not-a-digest'), (REVISION, '0' * 64)]:
            with self.subTest(revision=revision, digest=digest), self.assertRaises(ValueError):
                read_pinned_dispatcher(self.artifact, revision, digest)

    def test_missing_symlink_empty_and_directory_refused(self):
        link = self.root / 'link.py'
        link.symlink_to(self.artifact)
        empty = self.root / 'empty.py'
        empty.touch()
        for artifact in [self.root / 'missing.py', link, empty, self.root]:
            with self.subTest(artifact=artifact), self.assertRaises(ValueError):
                read_pinned_dispatcher(artifact, REVISION, SHA)

    def test_public_context_does_not_read_dispatcher(self):
        module = release_module()
        with patch.object(module, '_dispatcher_input', side_effect=AssertionError('private read')):
            self.assertEqual(module._dispatcher_context(True, False, None, None, None), ({}, None))
            with self.assertRaisesRegex(RuntimeError, 'public core'):
                module._dispatcher_context(True, False, self.artifact, REVISION, SHA)

    def test_implicit_mode_and_missing_pin_fail_before_private_read(self):
        module = release_module()
        with patch.object(module, '_dispatcher_input', side_effect=AssertionError('private read')):
            for mode, artifact, revision, digest in [(False, None, None, None),
                    (False, self.artifact, REVISION, SHA), (True, self.artifact, REVISION, None)]:
                with self.subTest(mode=mode), self.assertRaisesRegex(RuntimeError, 'choose --public-core'):
                    module._dispatcher_context(False, mode, artifact, revision, digest)

    def test_private_context_has_exact_synthetic_bytes(self):
        module = release_module()
        additions, receipt = module._dispatcher_context(False, True, self.artifact, REVISION, SHA)
        self.assertEqual(additions, {MEMBER: PAYLOAD})
        self.assertEqual(receipt['sha256'], SHA)
        with self.assertRaisesRegex(ValueError, 'differs'):
            module._dispatcher_context(False, True, self.artifact, REVISION, '0' * 64)

    def context_fixture(self, module, *, tracked_dispatcher=False):
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode='w') as stream:
            files = {'src/universal_userio/service.py': b'public core'}
            if tracked_dispatcher:
                files[MEMBER] = b'forbidden tracked fixture'
            for name, body in files.items():
                member = tarfile.TarInfo(name)
                member.size = len(body)
                stream.addfile(member, io.BytesIO(body))
        fake_manifest = types.SimpleNamespace(build_manifest=lambda *args, **kwargs: {
            'schema_version': 1, 'commit': REVISION, 'manifest_sha256': SHA})
        return (patch.object(module, '_resolve_published_revision', return_value=(REVISION, False)),
                patch.object(module.subprocess, 'check_output', return_value=archive.getvalue()),
                patch.dict(sys.modules, {'runtime_release': fake_manifest}),
                patch.object(module, '_legacy_additions', return_value={}))

    def test_generated_context_public_no_dispatcher_private_requires_explicit_pins(self):
        module = release_module()
        p1, p2, p3, p4 = self.context_fixture(module)
        public = self.root / 'public.tar'
        private = self.root / 'private.tar'
        with p1, p2, p3, p4:
            with self.assertRaises(RuntimeError):
                module.build_context(private)
            self.assertFalse(private.exists())
            module.build_context(public, public_core=True)
            module.build_context(private, private_dispatcher_context=True, dispatcher_artifact=self.artifact,
                                 dispatcher_revision=REVISION, dispatcher_sha256=SHA,
                                 asterisk_receipt=self.artifact, asterisk_root=self.root)
        with tarfile.open(public) as result:
            self.assertNotIn(MEMBER, result.getnames())
            self.assertIn('src/universal_userio/service.py', result.getnames())
        with tarfile.open(private) as result:
            self.assertEqual(result.extractfile(MEMBER).read(), PAYLOAD)
            self.assertEqual(result.getmember(MEMBER).mode, 0o644)
        self.assertEqual(stat.S_IMODE(private.stat().st_mode), 0o600)

    def test_legacy_himalaya_inputs_are_pinned_not_host_copy(self):
        module = release_module()
        fake_public = {'deploy/containers/external/himalaya': b'pinned fixture',
                       'deploy/containers/external/himalaya-licenses/LICENSE-MIT': b'license fixture'}
        fake_modules = {'portable_voice_manifest': types.SimpleNamespace(load_locked_asterisk=lambda *args: {}),
                        'acquire_himalaya': types.SimpleNamespace(context_inputs=lambda: fake_public)}
        with patch.dict(sys.modules, fake_modules), patch.object(Path, 'read_bytes', side_effect=AssertionError('host binary read')):
            self.assertEqual(module._legacy_additions(b'archive fixture', REVISION, self.artifact, self.root), fake_public)

    def test_public_core_never_reads_host_binary_inputs(self):
        module = release_module()
        p1, p2, p3, _ = self.context_fixture(module)
        dest = self.root / 'public-clean.tar'
        with p1, p2, p3, patch.object(module, '_legacy_additions', side_effect=AssertionError('host input')):
            module.build_context(dest, public_core=True)
        with tarfile.open(dest) as result:
            self.assertFalse(any(name.startswith('deploy/containers/external/') for name in result.getnames()))

    def test_tracked_dispatcher_rejected_before_public_output(self):
        module = release_module()
        p1, p2, p3, p4 = self.context_fixture(module, tracked_dispatcher=True)
        public = self.root / 'public.tar'
        with p1, p2, p3, p4, self.assertRaisesRegex(RuntimeError, 'must not be tracked'):
            module.build_context(public, public_core=True)
        self.assertFalse(public.exists())

    def test_portable_voice_requires_explicit_pinned_adapter_and_asterisk(self):
        module = release_module()
        p1, p2, p3, p4 = self.context_fixture(module)
        dest = self.root / 'voice.tar'
        with p1, p2, p3, p4, patch.object(module, '_legacy_additions', side_effect=AssertionError('host binary read')):
            with self.assertRaisesRegex(RuntimeError, 'explicit'):
                module.build_context(dest, portable_voice=True)
            self.assertFalse(dest.exists())
        p1, p2, p3, p4 = self.context_fixture(module)
        private = types.SimpleNamespace(build_private_context=lambda *args, **kwargs: None)
        with p1, p2, p3, p4, patch.dict(sys.modules, {'portable_voice_manifest': private}), \
                patch.object(private, 'build_private_context', return_value={}) as build:
            module.build_context(dest, portable_voice=True, adapter_artifact=self.artifact,
                                 asterisk_receipt=self.artifact, asterisk_root=self.root)
            build.assert_called_once()
            self.assertEqual(build.call_args.kwargs['adapter_path'], self.artifact)
            self.assertEqual(build.call_args.kwargs['receipt_path'], self.artifact)
            self.assertEqual(build.call_args.kwargs['artifact_root'], self.root)

    def test_legacy_requires_explicit_asterisk_and_public_refuses_artifacts(self):
        module = release_module()
        p1, p2, p3, p4 = self.context_fixture(module)
        dest = self.root / 'legacy.tar'
        with p1, p2, p3, p4:
            with self.assertRaisesRegex(RuntimeError, 'explicit'):
                module.build_context(dest, private_dispatcher_context=True, dispatcher_artifact=self.artifact,
                                     dispatcher_revision=REVISION, dispatcher_sha256=SHA)
            with self.assertRaisesRegex(RuntimeError, 'public core'):
                module.build_context(dest, public_core=True, asterisk_receipt=self.artifact,
                                     asterisk_root=self.root)
        self.assertFalse(dest.exists())

    def test_portable_voice_refuses_private_inputs_and_tracked_dispatcher(self):
        module = release_module()
        p1, p2, p3, p4 = self.context_fixture(module)
        dest = self.root / 'voice.tar'
        with p1, p2, p3, p4, self.assertRaisesRegex(RuntimeError, 'does not accept'):
            module.build_context(dest, portable_voice=True, dispatcher_artifact=self.artifact)
        self.assertFalse(dest.exists())
        p1, p2, p3, p4 = self.context_fixture(module, tracked_dispatcher=True)
        with p1, p2, p3, p4, self.assertRaisesRegex(RuntimeError, 'must not be tracked'):
            module.build_context(dest, portable_voice=True)
        self.assertFalse(dest.exists())

    def test_private_context_wont_overwrite_existing_or_follow_symlink(self):
        module = release_module()
        for destination in (self.artifact, self.root / 'output-link'):
            if not destination.exists():
                destination.symlink_to(self.artifact)
            p1, p2, p3, p4 = self.context_fixture(module)
            with p1, p2, p3, p4, self.assertRaises(FileExistsError):
                module.build_context(destination, private_dispatcher_context=True,
                    dispatcher_artifact=self.artifact, dispatcher_revision=REVISION, dispatcher_sha256=SHA,
                    asterisk_receipt=self.artifact, asterisk_root=self.root)
            self.assertEqual(self.artifact.read_bytes(), PAYLOAD)


if __name__ == '__main__':
    unittest.main()
