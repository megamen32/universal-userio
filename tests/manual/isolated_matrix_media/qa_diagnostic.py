"""Allowlisted QA failure evidence; never serialize provider URLs or exceptions."""
import json
import os
from pathlib import Path
from urllib.error import HTTPError

PHASES = frozenset({
    'unknown', 'namespace', 'service_readiness', 'register_a', 'register_b',
    'whoami_a', 'whoami_b', 'create_room', 'join_room', 'auth_server',
    'openid_verify', 'caller_setup', 'room_membership', 'room_state_before',
    'room_power_policy', 'room_power_before', 'room_power_override', 'room_power_readback',
    'unrelated_state_denial',
    'caller_start', 'caller_replay', 'caller_poll', 'caller_stop',
    'caller_terminal', 'room_state_after', 'recipient_ring_history',
    'recipient_openid', 'recipient_sfu_grant', 'recipient_membership',
    'recipient_leave', 'recipient_media',
})
REASONS = frozenset({
    'HTTPError', 'RuntimeError', 'PermissionError', 'TimeoutError', 'URLError',
    'OSError', 'ValueError', 'KeyError', 'FileNotFoundError', 'TypeError',
    'AssertionError', 'JSONDecodeError', 'ConnectionError', 'TimeoutExpired',
    'fixture_process_failed',
})
ADMISSIONS = ('not_attempted', 'attempted_unknown', 'accepted', 'completed')
MARKER = '/qa/media-admission.json'
ROUTES = {
    'register_a': ('POST', '/_matrix/client/v3/register'), 'register_b': ('POST', '/_matrix/client/v3/register'),
    'whoami_a': ('GET', '/_matrix/client/v3/account/whoami'), 'whoami_b': ('GET', '/_matrix/client/v3/account/whoami'),
    'create_room': ('POST', '/_matrix/client/v3/createRoom'), 'join_room': ('POST', '/_matrix/client/v3/join/{room}'),
    'room_membership': ('GET', '/_matrix/client/v3/rooms/{room}/joined_members'),
    'room_state_before': ('GET', '/_matrix/client/v3/rooms/{room}/state'),
    'room_state_after': ('GET', '/_matrix/client/v3/rooms/{room}/state'),
    'room_power_before': ('GET', '/_matrix/client/v3/rooms/{room}/state/m.room.power_levels/'),
    'room_power_override': ('PUT', '/_matrix/client/v3/rooms/{room}/state/m.room.power_levels/'),
    'room_power_readback': ('GET', '/_matrix/client/v3/rooms/{room}/state/m.room.power_levels/'),
    'unrelated_state_denial': ('PUT', '/_matrix/client/v3/rooms/{room}/state/{unrelated_type}/{key}'),
    'recipient_ring_history': ('GET', '/_matrix/client/v3/rooms/{room}/messages'),
    'recipient_openid': ('POST', '/_matrix/client/v3/user/{user}/openid/request_token'),
    'recipient_sfu_grant': ('POST', '/sfu/get'),
    'openid_verify': ('GET', '/_matrix/federation/v1/openid/userinfo'),
    'recipient_membership': ('PUT', '/_matrix/client/v3/rooms/{room}/state/{type}/{key}'),
    'recipient_leave': ('PUT', '/_matrix/client/v3/rooms/{room}/state/{type}/{key}'),
}
MATRIX_ERRORS = frozenset({
    'M_FORBIDDEN', 'M_LIMIT_EXCEEDED', 'M_UNAUTHORIZED', 'M_UNKNOWN_TOKEN',
    'M_MISSING_TOKEN', 'M_BAD_JSON', 'M_NOT_JSON', 'M_INVALID_PARAM',
    'M_USER_IN_USE', 'M_INVALID_USERNAME', 'M_UNRECOGNIZED', 'M_NOT_FOUND',
    'M_UNKNOWN', 'M_CAPTCHA_REQUIRED', 'M_MISSING_PARAM',
    'M_UNSUPPORTED_ROOM_VERSION', 'M_INCOMPATIBLE_ROOM_VERSION',
    'M_RESOURCE_LIMIT_EXCEEDED', 'M_EXCLUSIVE', 'M_USER_DEACTIVATED',
})


def _phase(value):
    return value if value in PHASES else 'unknown'


def _classification(error):
    reason = type(error).__name__
    status = error.code if isinstance(error, HTTPError) else None
    status = status if type(status) is int and 100 <= status <= 599 else None
    matrix_error = None
    if isinstance(error, HTTPError):
        # A bounded local response may contain a standard Matrix errcode.
        # Never retain or emit the response body, URL, headers or message.
        try:
            raw = error.read(4097)
            if len(raw) <= 4096:
                code = json.loads(raw).get('errcode')
                if isinstance(code, str) and code in MATRIX_ERRORS:
                    matrix_error = code
        except (OSError, ValueError, TypeError, AttributeError, RecursionError):
            pass
    return reason if reason in REASONS else 'fixture_process_failed', status, matrix_error


class PhaseFailure(Exception):
    def __init__(self, phase, error):
        self.phase = _phase(phase)
        self.reason, self.http_status, self.matrix_errcode = _classification(error)
        if isinstance(error, PhaseFailure):
            self.phase, self.reason, self.http_status, self.matrix_errcode = error.phase, error.reason, error.http_status, error.matrix_errcode
        super().__init__(self.phase)


def at_phase(phase, action, *args, **kwargs):
    try:
        return action(*args, **kwargs)
    except Exception as error:
        raise PhaseFailure(phase, error) from None


def admission_fields(admission):
    if admission not in ADMISSIONS:
        admission = 'unknown'
    return {'admission': admission, 'start_attempted':
            None if admission == 'unknown' else admission != 'not_attempted'}


def failure(error, phase, admission):
    classified = error if isinstance(error, PhaseFailure) else PhaseFailure(phase, error)
    method, route = ROUTES.get(classified.phase, (None, None))
    return {'result': 'FAIL', 'phase': classified.phase, 'reason': classified.reason,
            'method': method, 'route_template': route, 'http_status': classified.http_status,
            'matrix_errcode': classified.matrix_errcode, **admission_fields(admission)}


def unique_json(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate diagnostic key')
        result[key] = value
    return result


def decode_failure(raw):
    if len(raw) > 4096:
        raise ValueError('diagnostic receipt exceeds bound')
    value = json.loads(raw, object_pairs_hook=unique_json)
    if (not isinstance(value, dict)
            or set(value) != {'result', 'phase', 'reason', 'method', 'route_template', 'http_status', 'matrix_errcode', 'admission', 'start_attempted'}
            or value['result'] != 'FAIL' or value['phase'] not in PHASES or value['reason'] not in REASONS
            or value['admission'] not in (*ADMISSIONS, 'unknown')
            or value['start_attempted'] is not admission_fields(value['admission'])['start_attempted']):
        raise ValueError('invalid diagnostic receipt')
    if (value['method'], value['route_template']) != ROUTES.get(value['phase'], (None, None)):
        raise ValueError('invalid diagnostic route template')
    if value['matrix_errcode'] is not None and (value['reason'] != 'HTTPError' or value['matrix_errcode'] not in MATRIX_ERRORS):
        raise ValueError('invalid Matrix diagnostic code')
    status = value['http_status']
    if status is not None and (value['reason'] != 'HTTPError' or type(status) is not int or not 100 <= status <= 599):
        raise ValueError('invalid diagnostic status')
    return value


def decode_marker(raw):
    if len(raw) > 256:
        raise ValueError('admission marker exceeds bound')
    value = json.loads(raw, object_pairs_hook=unique_json)
    if (not isinstance(value, dict) or set(value) != {'admission', 'start_attempted'}
            or value['admission'] not in ADMISSIONS
            or value['start_attempted'] is not admission_fields(value['admission'])['start_attempted']):
        raise ValueError('invalid admission marker')
    return value


class Progress:
    """Only the synthetic caller advances admission; persist before start."""
    def __init__(self, marker=MARKER):
        self.marker = Path(marker)
        self.phase = 'namespace'
        self.admission = 'not_attempted'

    def enter(self, phase):
        self.phase = _phase(phase)

    def record(self, admission):
        if admission not in ADMISSIONS or ADMISSIONS.index(admission) < ADMISSIONS.index(self.admission):
            raise ValueError('invalid admission progression')
        temp = self.marker.with_suffix('.next')
        with temp.open('x') as stream:
            json.dump(admission_fields(admission), stream)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temp, self.marker)
        fd = os.open(self.marker.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
        self.admission = admission
