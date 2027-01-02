"""Offline safety and signal oracle tests; never contact a server."""
import importlib.util
import json
from pathlib import Path
import struct
import unittest

ROOT = Path(__file__).parents[1] / 'tests/manual/isolated_matrix_media'
spec = importlib.util.spec_from_file_location('isolated_matrix_media_fixture', ROOT / 'fixture.py')
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class SignalTest(unittest.TestCase):
    def test_silence_and_wrong_direction_cannot_pass(self):
        a, b = fixture.probe('a'), fixture.probe('b')
        self.assertTrue(fixture.recognize(a, 'a'))
        self.assertTrue(fixture.recognize(b, 'b'))
        for bad in (b, bytes(len(a)), a[:100]):
            self.assertFalse(fixture.recognize(bad, 'a'))

    def test_delay_and_attenuation_do_not_hide_correct_probe(self):
        a = fixture.probe('a')
        samples = [v[0] // 4 for v in struct.iter_unpack('<h', a)]
        altered = bytes(8820) + struct.pack(f'<{len(samples)}h', *samples)
        self.assertTrue(fixture.recognize(altered, 'a'))


class IsolationTest(unittest.TestCase):
    room = '!localQA:matrix-qa.invalid'

    def test_only_exact_synthetic_binding_is_admitted(self):
        request = {'call': {'room_id': self.room, 'target': fixture.USERS['b'],
                            'account_ref': 'matrix:qa-a'},
                   'account': {'homeserver': fixture.MATRIX, 'matrix_user_id': fixture.USERS['a']},
                   'identity': {'user_id': fixture.USERS['a'], 'device_id': fixture.DEVICES['a']}}
        fixture.require_binding(request, self.room, 'userio-qa')
        for section, key, value in (
                ('call', 'target', '+70000000000'), ('call', 'target', '@alice:external.invalid'),
                ('call', 'room_id', '!other:matrix-qa.invalid'), ('call', 'account_ref', 'matrix:other'),
                ('account', 'homeserver', 'https://external.invalid'),
                ('identity', 'device_id', fixture.DEVICES['b'])):
            bad = {k: dict(v) for k, v in request.items()}
            bad[section][key] = value
            with self.assertRaises(PermissionError):
                fixture.require_binding(bad, self.room, 'userio-qa')
        with self.assertRaises(PermissionError):
            fixture.require_binding(request, self.room, 'default')

    def test_openid_grant_cannot_escape_room_or_identity(self):
        valid = {'room': self.room, 'device_id': fixture.DEVICES['a'], 'openid_token': {
            'matrix_server_name': fixture.DOMAIN, 'access_token': 'ephemeral'}}
        self.assertEqual(fixture.authorize_grant(valid, self.room, lambda _: fixture.USERS['a']),
                         fixture.USERS['a'] + ':' + fixture.DEVICES['a'])
        for wrong in ({**valid, 'room': '!other:matrix-qa.invalid'},
                      {**valid, 'device_id': fixture.DEVICES['b']},
                      {**valid, 'openid_token': {**valid['openid_token'], 'matrix_server_name': 'external.invalid'}}):
            with self.assertRaises(PermissionError):
                fixture.authorize_grant(wrong, self.room, lambda _: fixture.USERS['a'])
        with self.assertRaises(PermissionError):
            fixture.authorize_grant(valid, self.room, lambda _: '@alice:external.invalid')

    def test_room_readback_must_be_private_and_nonfederated(self):
        events = [
            {'type': 'm.room.create', 'state_key': '', 'content': {'m.federate': False}},
            {'type': 'm.room.join_rules', 'state_key': '', 'content': {'join_rule': 'invite'}},
            {'type': 'm.room.guest_access', 'state_key': '', 'content': {'guest_access': 'forbidden'}},
        ]
        fixture.require_room_state(events)
        for bad in (events[1:], [{**events[0], 'content': {'m.federate': True}}, *events[1:]],
                    [events[0], {**events[1], 'content': {'join_rule': 'public'}}, events[2]],
                    events + [{'type': 'm.room.encryption', 'state_key': '', 'content': {}}]):
            with self.assertRaises(PermissionError):
                fixture.require_room_state(bad)

    def test_rtc_member_power_is_only_changed_event_and_wrong_member_denied(self):
        import copy
        original = {'users': {fixture.USERS['a']: 100}, 'users_default': 0,
                    'state_default': 50, 'events_default': 0,
                    'events': {'m.room.power_levels': 100, 'm.room.encryption': 100,
                               'm.room.name': 50, 'm.room.server_acl': 100},
                    'ban': 50, 'kick': 50, 'redact': 50, 'invite': 0}
        unchanged = copy.deepcopy(original)
        expected = fixture.rtc_member_power(original)
        self.assertEqual(original, unchanged)
        self.assertEqual(expected, {**original, 'events': {**original['events'],
                        fixture.RTC_MEMBER: 0}})
        fixture.require_rtc_power(expected, expected)
        for bad in ({**expected, 'state_default': 0}, {**expected, 'users_default': 50},
                    {**expected, 'users': {**expected['users'], fixture.USERS['b']: 100}},
                    {**expected, 'events': {fixture.RTC_MEMBER: 0}},
                    {**expected, 'events': {**expected['events'], 'org.userio.qa.unrelated': 0}}):
            with self.assertRaises(PermissionError):
                fixture.require_rtc_power(bad, expected)
        with self.assertRaises(PermissionError):
            fixture.rtc_member_power({**original, 'users': {**original['users'], '@third:matrix-qa.invalid': 0}})
        fixture.require_members(fixture.USERS.values())
        with self.assertRaises(PermissionError):
            fixture.require_members([*fixture.USERS.values(), '@third:matrix-qa.invalid'])

    def test_manifest_has_closed_network_and_no_host_credentials(self):
        items = json.loads((ROOT / 'k3s.json').read_text())['items']
        self.assertEqual({i['kind'] for i in items}, {'Namespace', 'NetworkPolicy', 'Job'})
        self.assertTrue(all(i['metadata'].get('namespace', 'userio-qa') == 'userio-qa' for i in items))
        policy = next(i['spec'] for i in items if i['kind'] == 'NetworkPolicy')
        self.assertEqual(policy, {'podSelector': {}, 'policyTypes': ['Ingress', 'Egress'], 'ingress': [], 'egress': []})
        job = next(i['spec'] for i in items if i['kind'] == 'Job')
        self.assertEqual(job['backoffLimit'], 0)
        pod = job['template']['spec']
        self.assertFalse(pod['automountServiceAccountToken'])
        self.assertTrue(all('emptyDir' in v for v in pod['volumes']))
        self.assertFalse(any(pod.get(k, False) for k in ('hostNetwork', 'hostPID', 'hostIPC')))
        for container in pod['initContainers'] + pod['containers']:
            self.assertFalse(container['securityContext']['allowPrivilegeEscalation'])
            self.assertFalse(container['securityContext'].get('privileged', False))
            self.assertFalse(container.get('envFrom'))
            self.assertFalse(container.get('ports'))


class HostedWorkflowTest(unittest.TestCase):
    def setUp(self):
        hosted_spec = importlib.util.spec_from_file_location('isolated_matrix_hosted', ROOT / 'hosted.py')
        self.hosted = importlib.util.module_from_spec(hosted_spec)
        hosted_spec.loader.exec_module(self.hosted)

    def test_hosted_plan_uses_only_isolated_namespace_and_bounded_owned_scratch(self):
        image = 'sha256:' + 'a' * 64
        names = self.hosted.Names('userio-qa-fixture')
        network = self.hosted.network_argv(names)
        self.assertIn('--internal', network)
        self.assertIn('com.docker.network.bridge.gateway_mode_ipv4=isolated', network)
        volume = self.hosted.volume_argv(names)
        self.assertIn('type=tmpfs', volume)
        self.assertIn('o=size=128m,uid=10001,gid=10001,mode=0700', volume)
        anchor = self.hosted.anchor_argv(names, image)
        self.assertIn('type=volume,source=' + names.scratch + ',target=/qa,volume-nocopy', anchor)
        self.assertIn(names.network, anchor)
        self.assertIn('127.0.0.1', anchor)
        for role in ('prepare', 'synapse', 'livekit', 'media'):
            cmd = self.hosted.container_argv(names, role, image, '172.20.0.2')
            self.assertIn('container:' + names.anchor, cmd)
            self.assertIn('10001:10001', cmd)
            self.assertIn('--read-only', cmd)
            self.assertIn('no-new-privileges', cmd)
            self.assertIn('ALL', cmd)
            self.assertIn('QA_NAMESPACE=userio-qa', cmd)
            self.assertIn('QA_POD_IP=172.20.0.2', cmd)
            self.assertFalse(any(x in cmd for x in ('--privileged', '--publish', '-p', '--pid', 'host', '--volume', '-v')))
            mounts = [cmd[i + 1] for i, x in enumerate(cmd) if x == '--mount']
            self.assertTrue(all(m.startswith('type=volume,source=' + names.scratch + ',target=') for m in mounts))
        self.assertRaises(ValueError, self.hosted.container_argv, names, 'media', image, '8.8.8.8')

    def test_workflow_exports_only_pre_run_image_then_separate_sanitized_receipt(self):
        workflow = (ROOT.parents[2] / '.github/workflows/isolated-matrix-media.yml').read_text()
        for required in ('workflow_dispatch:', 'workflow_call:', 'contents: read',
                         'runs-on: ubuntu-latest', 'persist-credentials: false',
                         'docker save userio-matrix-media-qa:local | zstd',
                         'archive_sha256', 'source_tree', 'image_id'):
            self.assertIn(required, workflow)
        # The standing wrapper owns PR routing; the called media job still
        # rejects a fork, accepts its original own-PR rollback/manual routes,
        # and checks the exact integration candidate without credentials.
        self.assertNotIn('pull_request:', workflow)
        self.assertIn(
            "if: github.repository == 'megamen32/universal-userio' && "
            "(github.event_name != 'pull_request' || "
            "github.event.pull_request.head.repo.full_name == github.repository)", workflow
        )
        self.assertIn("ref: ${{ github.event.pull_request.head.sha || github.sha }}", workflow)
        self.assertNotIn('pull_request_target:', workflow)
        self.assertNotIn('    secrets:', workflow)
        self.assertLess(workflow.index('Upload pre-run QA image only'),
                        workflow.index('One isolated synthetic Matrix media call'))
        self.assertEqual(workflow.count('isolated_matrix_media/hosted.py'), 1)
        artifact = workflow[workflow.index('name: Upload pre-run QA image only'):
                            workflow.index('name: Fetch pinned synthetic service images')]
        self.assertIn('qa-image.tar.zst', artifact)
        self.assertIn('image-receipt.json', artifact)
        self.assertNotIn('media-receipt.json', artifact)
        proof = workflow[workflow.index('name: Upload sanitized media receipt only'):]
        self.assertIn('matrix-qa-proof/media-receipt.json', proof)
        self.assertNotIn('qa-image.tar.zst', proof)

    def test_qa_image_contains_mandatory_locked_native_core_before_runtime(self):
        dockerfile = (ROOT / 'Dockerfile').read_text()
        # The production build output is the sole UserIO wheel installed in QA.
        # Installing a second, same-version distribution is not an artifact test:
        # pip will keep the first installed wheel.
        source = 'COPY --from=qa-native-wheel / /tmp/userio-wheel/'
        install = 'pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl'
        self.assertEqual(dockerfile.count(source), 1)
        self.assertEqual(dockerfile.count(install), 1)
        self.assertLess(dockerfile.index(source), dockerfile.index(install))
        self.assertNotIn('qa-core-wheel', dockerfile)
        build = (ROOT / 'build_image.sh').read_text()
        self.assertIn('--target native-core-wheel', build)
        self.assertIn('--build-context qa-native-wheel=', build)
        self.assertIn('assert callable(configured_read_evaluator())', dockerfile)
        self.assertNotIn('USERIO_CORE_READ_VALIDATION=python', dockerfile)
        self.assertLess(dockerfile.index('pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl'),
                        dockerfile.index('assert callable(configured_read_evaluator())'))
        self.assertLess(dockerfile.index('USER 10001:10001'),
                        dockerfile.index('assert callable(configured_read_evaluator())'))

    def test_qa_worker_spawn_preserves_native_default_without_provider_call(self):
        # Exercise the actual subprocess boundary with a synthetic admitted
        # transport request; stop before spawning any process or opening media.
        import ast
        import asyncio
        import sys
        from types import SimpleNamespace
        source_file = ROOT / 'run.py'
        node = next(n for n in ast.parse(source_file.read_text()).body
                    if isinstance(n, ast.AsyncFunctionDef) and n.name == 'voice_control')
        namespace = {}
        captured = []

        class StopBeforeSpawn(Exception):
            pass

        async def spawn(*args, **kwargs):
            captured.append(kwargs['env'])
            raise StopBeforeSpawn()

        room = '!localQA:matrix-qa.invalid'
        auth = 'http://isolated-auth.invalid'
        payload = {'call': {'room_id': room, 'target': fixture.USERS['b'],
                            'account_ref': 'matrix:qa-a'},
                   'account': {'homeserver': fixture.MATRIX,
                               'matrix_user_id': fixture.USERS['a']},
                   'identity': {'user_id': fixture.USERS['a'],
                                'device_id': fixture.DEVICES['a']},
                   'action': 'matrix_transport', 'rtc_auth_url': auth}

        async def read():
            return json.dumps(payload).encode() + b'\n'

        async def closed():
            pass

        namespace.update(
            json=json, os=SimpleNamespace(environ={'PATH': '/bin', 'QA_NAMESPACE': 'userio-qa'}),
            sys=sys, Path=Path, __file__=str(source_file),
            require_binding=fixture.require_binding, AUTH=auth,
            asyncio=SimpleNamespace(create_subprocess_exec=spawn, subprocess=asyncio.subprocess),
        )
        exec(compile(ast.Module(body=[node], type_ignores=[]), str(source_file), 'exec'), namespace)
        reader = SimpleNamespace(readline=read)
        writer = SimpleNamespace(close=lambda: None, wait_closed=closed)
        with self.assertRaises(StopBeforeSpawn):
            asyncio.run(namespace['voice_control'](reader, writer, '/tmp/synthetic', room, object()))
        self.assertEqual(len(captured), 1)
        self.assertEqual(captured[0]['AGENTCALL_TTS_PHONE_FALLBACK'], '0')
        self.assertNotEqual(captured[0].get('USERIO_CORE_READ_VALIDATION'), 'python')

    def test_sanitized_receipt_rejects_unknown_wrong_direction_or_extra_values(self):
        good = {'result': 'PASS', 'scope': 'isolated Matrix transport only',
                'caller_recognized': 'b', 'recipient_recognized': 'a',
                'caller_received_pcm_bytes': 1, 'recipient_received_pcm_bytes': 1,
                'completed': True, 'answered': True, 'same_request_id': True,
                'call_membership_cleared': True, 'physical_calls': 0,
                'admission': 'completed', 'start_attempted': True,
                'rtc_power_policy_verified': True, 'unrelated_state_denied': True,
                'exact_pair_verified': True}
        self.assertEqual(self.hosted.media_receipt(json.dumps(good).encode()), good)
        for bad in ({**good, 'recipient_recognized': 'b'}, {**good, 'physical_calls': 1},
                    {**good, 'caller_received_pcm_bytes': 0}, {**good, 'token': 'synthetic-private'},
                    {**good, 'completed': False}, {**good, 'result': 'UNKNOWN'},
                    {**good, 'unrelated_state_denied': False}, {**good, 'rtc_power_policy_verified': False}):
            with self.assertRaises(ValueError):
                self.hosted.media_receipt(json.dumps(bad).encode())
        with self.assertRaises(ValueError):
            self.hosted.media_receipt(b'unsanitized\n' + json.dumps(good).encode())


class NativeCoreImageTest(unittest.TestCase):
    def test_wheel_builder_copies_transitive_local_cargo_dependencies(self):
        import re

        repo = ROOT.parents[2]
        # QA imports the locked production stage, so audit its actual Cargo inputs.
        docker = (repo / 'Dockerfile').read_text()
        stage = docker.split('AS native-core-wheel', 1)[1].split('\nFROM ', 1)[0]
        copied = {}
        for line in stage.splitlines():
            if line.startswith('COPY '):
                *sources, destination = line.split()[1:]
                for source in sources:
                    copied[source] = (destination.rstrip('/') + '/' + Path(source).name
                                      if destination.endswith('/') else destination)
        pending = [repo / 'rust/userio-core-python']
        visited = set()
        while pending:
            crate = pending.pop().resolve()
            if crate in visited:
                continue
            visited.add(crate)
            manifest = crate / 'Cargo.toml'
            for item in ('Cargo.toml', 'Cargo.lock', 'src'):
                source = str((crate / item).relative_to(repo))
                self.assertEqual(copied.get(source), '/build/' + source,
                                 f'Production wheel build is missing {source}')
            # Local inline Cargo dependencies; registry dependencies are resolved by Cargo.
            for path in re.findall(r'path\s*=\s*"([^"]+)"', manifest.read_text()):
                self.assertTrue((crate / path / 'Cargo.toml').is_file(),
                                f'missing local dependency: {crate.name}/{path}')
                pending.append(crate / path)

    def test_exact_native_wheel_is_packaged_and_checked_before_media(self):
        repo = ROOT.parents[2]
        docker = (ROOT / 'Dockerfile').read_text()
        build = (ROOT / 'build_image.sh').read_text()
        workflow = (repo / '.github/workflows/isolated-matrix-media.yml').read_text()
        scenario = (ROOT / 'run.py').read_text()
        for required in ('--target native-core-wheel', 'org.opencontainers.image.revision',
                         '/out/userio-wheel/.', '--build-context qa-native-wheel='):
            self.assertIn(required, build)
        self.assertIn('tests/manual/isolated_matrix_media/build_image.sh', workflow)
        self.assertIn('COPY --from=qa-native-wheel / /tmp/userio-wheel/', docker)
        self.assertIn('pip install --no-deps --no-cache-dir /tmp/userio-wheel/*.whl', docker)
        self.assertIn('scripts/check_installed_native_core.py', docker)
        self.assertIn('python -I /opt/qa/check_installed_native_core.py', docker)
        self.assertNotIn('USERIO_CORE_READ_VALIDATION', docker + build + scenario)
        self.assertLess(scenario.index("progress.record('not_attempted')"),
                        scenario.index('require_native_core(sys.executable'))
        self.assertLess(scenario.index('require_native_core(sys.executable'),
                        scenario.index("progress.enter('service_readiness')"))

    def test_clean_interpreter_without_actual_abi_is_refused_before_admission(self):
        import os
        import runpy
        import tempfile
        import venv
        preflight = runpy.run_path(str(ROOT / 'native_core_preflight.py'))
        diagnostic = runpy.run_path(str(ROOT / 'qa_diagnostic.py'))
        with tempfile.TemporaryDirectory() as root:
            venv.EnvBuilder(with_pip=False).create(root)
            executable = Path(root) / ('Scripts/python.exe' if os.name == 'nt' else 'bin/python')
            checker = ROOT.parents[2] / 'scripts/check_installed_native_core.py'
            with self.assertRaises(RuntimeError) as raised:
                preflight['require_native_core'](executable, checker)
        self.assertEqual(raised.exception.args, ('qa_native_core_unavailable',))
        receipt = diagnostic['failure'](raised.exception, 'native_core_preflight', 'not_attempted')
        self.assertEqual(receipt['phase'], 'native_core_preflight')
        self.assertEqual(receipt['failure_code'], 'qa_native_core_unavailable')
        self.assertFalse(receipt['start_attempted'])
        self.assertEqual(receipt['admission'], 'not_attempted')


class ConstraintsTest(unittest.TestCase):
    def test_extras_removed_only_from_exact_pins_and_markers_preserved(self):
        module_spec = importlib.util.spec_from_file_location('qa_constraints', ROOT / 'constraints.py')
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        raw = 'matrix-nio[e2e]==0.26.0\nPyJWT==2.15.1; python_version >= "3.12"\n'
        self.assertEqual(module.normalize(raw),
                         'matrix-nio==0.26.0\nPyJWT==2.15.1; python_version >= "3.12"\n')
        for invalid in ('matrix-nio[e2e]', 'matrix-nio>=0.26', 'matrix-nio==0.26.*',
                        'matrix-nio==0.26,<1', 'matrix-nio @ https://example.invalid/x',
                        '-r other.txt', 'matrix-nio==not-a-version', 'broken['):
            with self.assertRaises(ValueError, msg=invalid):
                module.normalize(invalid)
        repo_pins = (ROOT.parents[2] / 'deploy/containers/requirements.txt').read_text()
        clean = module.normalize(repo_pins)
        self.assertIn('matrix-nio==0.26.0\n', clean)
        self.assertNotIn('matrix-nio[e2e]', clean)
        self.assertIn('livekit==1.1.20\n', clean)
        self.assertIn('numpy==2.5.4\n', clean)
        self.assertEqual(len(clean.splitlines()), len([line for line in repo_pins.splitlines()
                                                      if line.strip() and not line.lstrip().startswith('#')]))


class DiagnosticTest(unittest.TestCase):
    def test_safe_internal_code_and_media_observations_never_reflect_raw_record(self):
        spec = importlib.util.spec_from_file_location('matrix_qa_diagnostic', ROOT / 'qa_diagnostic.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        progress = module.Progress()
        progress.observe_call({'status': 'failed', 'error': 'RuntimeError', 'answered': True,
                               'received_audio_bytes': 2, 'room_id': 'private-room',
                               'source': 'private-record', 'warning': 'private-warning'})
        progress.observe_worker({'event': 'prepared', 'callId': 'private-id'})
        progress.observe_worker({'event': 'error', 'reason': 'RuntimeError',
                                 'phase': 'voice_conversation', 'qa_failure_code': 'recipient_probe_not_recognized',
                                 'text': 'private-log'})
        progress.observe_media(True, False)
        result = module.failure(RuntimeError('qa_call_ended_before_media_proof'), 'caller_poll',
                                'accepted', progress.evidence)
        self.assertEqual(result['failure_code'], 'qa_call_ended_before_media_proof')
        self.assertEqual(result['media_evidence']['call_status'], 'failed')
        self.assertTrue(result['media_evidence']['call_answered'])
        self.assertTrue(result['media_evidence']['received_pcm_observed'])
        self.assertTrue(result['media_evidence']['recipient_recognized_a'])
        self.assertFalse(result['media_evidence']['caller_recognized_b'])
        self.assertTrue(result['media_evidence']['worker_prepared'])
        self.assertTrue(result['media_evidence']['worker_error'])
        self.assertEqual(result['media_evidence']['worker_phase'], 'voice_conversation')
        self.assertEqual(result['media_evidence']['worker_failure_code'], 'recipient_probe_not_recognized')
        self.assertNotIn('private', json.dumps(result))
        self.assertEqual(module.decode_failure(json.dumps(result).encode()), result)
        self.assertIsNone(module.failure(RuntimeError('private-log'), 'caller_poll', 'accepted')['failure_code'])
        for bad in ({**result, 'failure_code': 'private'},
                    {**result, 'media_evidence': {**result['media_evidence'], 'worker_phase': 'private'}},
                    {**result, 'media_evidence': {**result['media_evidence'], 'call_status': 'private'}},
                    {**result, 'media_evidence': {**result['media_evidence'], 'record': 'private'}}):
            with self.assertRaises(ValueError):
                module.decode_failure(json.dumps(bad).encode())

    def test_http_error_receipt_is_allowlisted_and_admission_explicit(self):
        from urllib.error import HTTPError
        from io import BytesIO
        spec = importlib.util.spec_from_file_location('matrix_qa_diagnostic', ROOT / 'qa_diagnostic.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        error = HTTPError('http://private.invalid/?token=never-show', 403, 'private-body',
                          {'Authorization': 'private-header'},
                          BytesIO(b'{"errcode":"M_FORBIDDEN","error":"private-body"}'))
        wrapped = module.PhaseFailure('register_a', error)
        receipt = module.failure(wrapped, 'unknown', 'not_attempted')
        self.assertEqual(receipt, {'result': 'FAIL', 'reason': 'HTTPError', 'phase': 'register_a',
                                  'method': 'POST', 'route_template': '/_matrix/client/v3/register',
                                  'http_status': 403, 'matrix_errcode': 'M_FORBIDDEN',
                                  'failure_code': None, 'media_evidence': module.empty_evidence(),
                                  'admission': 'not_attempted', 'start_attempted': False})
        self.assertNotIn('private', json.dumps(receipt))
        self.assertEqual(module.failure(error, 'caller_start', 'attempted_unknown')['start_attempted'], True)
        self.assertEqual(module.failure(error, 'caller_start', 'attempted_unknown')['admission'], 'attempted_unknown')
        self.assertEqual(module.failure(RuntimeError('private'), 'private-phase', 'unknown')['phase'], 'unknown')
        self.assertIsNone(module.failure(RuntimeError('private'), 'private-phase', 'unknown')['start_attempted'])
        self.assertEqual(module.decode_failure(json.dumps(receipt).encode()), receipt)
        for bad in ({**receipt, 'url': 'private'}, {**receipt, 'phase': 'private-phase'},
                    {**receipt, 'http_status': 999}, {**receipt, 'start_attempted': True},
                    {**receipt, 'route_template': 'private'}, {**receipt, 'matrix_errcode': 'private'}):
            with self.assertRaises(ValueError):
                module.decode_failure(json.dumps(bad).encode())
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as directory:
            path = Path(directory) / 'admission.json'
            progress = module.Progress(path)
            for state in module.ADMISSIONS:
                progress.record(state)
                self.assertEqual(module.decode_marker(path.read_bytes()), module.admission_fields(state))
            with self.assertRaises(ValueError):
                progress.record('not_attempted')


if __name__ == '__main__':
    unittest.main()
