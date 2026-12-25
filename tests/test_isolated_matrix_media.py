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


if __name__ == '__main__':
    unittest.main()
