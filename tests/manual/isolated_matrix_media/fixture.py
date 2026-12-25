"""Pure policy and PCM probe oracle; no provider/network effects."""
from __future__ import annotations

import json
import math
import re
import struct

DOMAIN = 'matrix-qa.invalid'
NAMESPACE = 'userio-qa'
MATRIX = 'http://127.0.0.1:18765'
AUTH = 'http://127.0.0.1:18769'
SFU = 'ws://127.0.0.1:18766'
USERS = {name: '@qa-' + name + ':' + DOMAIN for name in ('a', 'b')}
DEVICES = {name: 'QA_' + name.upper() for name in USERS}
RTC_MEMBER = 'org.matrix.msc3401.call.member'
UNRELATED_STATE = 'org.userio.qa.unrelated'
FREQUENCIES = {'a': 730, 'b': 1270}
RATE = 48000
FRAME = 960  # 20ms, 48kHz mono PCM16


def require_namespace(namespace):
    if namespace != NAMESPACE:
        raise PermissionError('isolated_namespace_required')


def require_room(room):
    if not isinstance(room, str) or re.fullmatch(r'![A-Za-z0-9_-]+:matrix-qa\.invalid', room) is None:
        raise PermissionError('isolated_room_required')


def require_binding(request, room, namespace):
    require_namespace(namespace)
    require_room(room)
    call, account, identity = (request.get(key, {}) for key in ('call', 'account', 'identity'))
    if (call.get('room_id') != room or call.get('target') != USERS['b']
            or call.get('account_ref') != 'matrix:qa-a' or account.get('homeserver') != MATRIX
            or account.get('matrix_user_id') != USERS['a'] or identity.get('user_id') != USERS['a']
            or identity.get('device_id') != DEVICES['a'] or request.get('voice_ai') is not None):
        raise PermissionError('isolated_account_binding_required')


def authorize_grant(request, room, verify_openid):
    require_room(room)
    oid = request.get('openid_token', {})
    if (request.get('room') != room or oid.get('matrix_server_name') != DOMAIN
            or not isinstance(oid.get('access_token'), str) or not oid['access_token']):
        raise PermissionError('isolated_openid_scope_required')
    who = verify_openid(oid['access_token'])
    alias = next((name for name, value in USERS.items() if value == who), None)
    if alias is None or request.get('device_id') != DEVICES[alias]:
        raise PermissionError('isolated_openid_identity_required')
    return who + ':' + DEVICES[alias]


def require_members(joined):
    if set(joined) != set(USERS.values()):
        raise PermissionError('isolated_exact_pair_required')


def require_room_state(events):
    state = {(e.get('type'), e.get('state_key')): e.get('content', {}) for e in events}
    if (state.get(('m.room.create', ''), {}).get('m.federate') is not False
            or state.get(('m.room.join_rules', ''), {}).get('join_rule') != 'invite'
            or state.get(('m.room.guest_access', ''), {}).get('guest_access', 'forbidden') != 'forbidden'
            or ('m.room.encryption', '') in state):
        raise PermissionError('closed_unencrypted_nonfederated_room_required')


def rtc_member_power(current):
    """Keep the actual server defaults, adding just the synthetic RTC state event.

    Synapse's createRoom nested events override replaces the whole map. Take
    the actual existing power state instead so every other key is retained.
    """
    if not isinstance(current, dict):
        raise PermissionError('isolated_power_policy_required')
    users, events = current.get('users'), current.get('events')
    if (not isinstance(users, dict) or not isinstance(events, dict)
            or not set(users) <= set(USERS.values())
            or any(type(level) is not int for level in users.values())
            or users.get(USERS['a']) != 100 or users.get(USERS['b'], 0) != 0
            or type(current.get('users_default', 0)) is not int or current.get('users_default', 0) != 0
            or type(current.get('state_default', 50)) is not int or current.get('state_default', 50) != 50
            or any(not isinstance(kind, str) or type(level) is not int for kind, level in events.items())
            or events.get(UNRELATED_STATE, 50) < 50):
        raise PermissionError('isolated_default_power_policy_required')
    return {**current, 'events': {**events, RTC_MEMBER: 0}}


def require_rtc_power(actual, expected):
    normalized = rtc_member_power(actual)
    if (json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True)
            or normalized != actual):
        raise PermissionError('isolated_rtc_power_readback_mismatch')


def probe(alias):
    """One second of nonmusical test signal, different for each direction."""
    frequency = FREQUENCIES[alias]
    return struct.pack(f'<{RATE}h', *(round(10000 * math.sin(2 * math.pi * frequency * i / RATE))
                                     for i in range(RATE)))


def _energy(samples, frequency):
    # Orthogonal sinusoidal projection; independent of transport delay/phase.
    angle = 2 * math.pi * frequency / (RATE // 4)
    sine = sum(v * math.sin(angle * i) for i, v in enumerate(samples))
    cosine = sum(v * math.cos(angle * i) for i, v in enumerate(samples))
    return 2 * (sine * sine + cosine * cosine) / len(samples)


def recognize(pcm, alias):
    """Require at least three 100ms windows with the expected spectral signature.

    This is stricter than a nonzero byte count: silence, opposite direction,
    short frames and unrelated noise do not pass. Gain and phase may change.
    """
    if len(pcm) % 2 or len(pcm) < RATE * 2 * .3:
        return False
    samples = [v[0] for v in struct.iter_unpack('<h', pcm)][::4]
    frequency = FREQUENCIES[alias]
    other = FREQUENCIES['b' if alias == 'a' else 'a']
    width = RATE // 40
    count = 0
    for start in range(0, len(samples) - width + 1, width):
        window = samples[start:start + width]
        total = sum(v * v for v in window)
        wanted, wrong = _energy(window, frequency), _energy(window, other)
        if total > width * 100**2 and wanted >= total * .45 and wanted >= wrong * 8:
            count += 1
    return count >= 3
