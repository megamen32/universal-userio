"""Allowlisted QA failure evidence; never serialize provider URLs or exceptions."""
import json
import os
from pathlib import Path
from urllib.error import HTTPError

PHASES = frozenset({
    'unknown', 'namespace', 'native_core_preflight', 'service_readiness', 'register_a', 'register_b',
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
    'BufferError', 'IncompleteReadError', 'InvalidStateError',
    'fixture_process_failed',
})
FAILURE_CODES = frozenset({
    'qa_native_core_unavailable', 'local_services_not_ready', 'real_matrix_ring_missing',
    'qa_receive_budget_exceeded',
    'caller_probe_not_recognized', 'unexpected_worker_event', 'qa_worker_failed',
    'qa_dispatch_failed', 'qa_call_not_accepted', 'qa_duplicate_changed_call',
    'qa_call_ended_before_media_proof', 'qa_peer_ended_early', 'qa_duplex_media_timeout',
    'qa_stop_not_acknowledged', 'qa_terminal_media_receipt_invalid',
    'qa_terminal_duplicate_changed', 'qa_stale_call_membership', 'missing_answer',
    'qa_capture_budget_exceeded', 'recipient_probe_not_recognized',
})
CALL_STATUSES = frozenset({'accepted', 'ringing', 'active', 'completed', 'failed', 'unanswered', 'unknown'})
WORKER_EVENTS = ('prepared', 'ringing', 'active', 'ended', 'error')
WORKER_PHASES = frozenset({
    'request_decode', 'worker_start', 'voice_adapter_import', 'voice_configuration',
    'matrix_room_preflight', 'matrix_openid', 'matrix_sfu_auth', 'matrix_rtc_join',
    'matrix_membership_publish', 'matrix_ring_publish', 'matrix_wait_answer',
    'voice_conversation', 'voice_prepare',
})
SAFE_CALL_REASONS = REASONS | {'voice_transport_error', 'control_connect_refused', 'unanswered'}
MEDIA_ENUMS = {'call_status': CALL_STATUSES, 'call_error': SAFE_CALL_REASONS,
               'worker_event': frozenset(WORKER_EVENTS), 'worker_reason': SAFE_CALL_REASONS,
               'worker_phase': WORKER_PHASES, 'worker_failure_code': FAILURE_CODES}
MEDIA_FLAGS = ('call_answered', 'received_pcm_observed', 'recipient_recognized_a',
               'caller_recognized_b', *('worker_' + event for event in WORKER_EVENTS))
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


def allowed(value, choices):
    return value if isinstance(value, str) and value in choices else None


def failure_code(error):
    # Compare a single exact local constant; never return arbitrary text.
    if isinstance(error, RuntimeError) and len(error.args) == 1:
        return allowed(error.args[0], FAILURE_CODES)
    return None


def empty_evidence():
    return {**dict.fromkeys(MEDIA_ENUMS), **dict.fromkeys(MEDIA_FLAGS, False)}


def validate_evidence(value):
    if (not isinstance(value, dict) or set(value) != set(MEDIA_ENUMS) | set(MEDIA_FLAGS)
            or any(value[key] is not None and allowed(value[key], choices) is None
                   for key, choices in MEDIA_ENUMS.items())
            or any(type(value[key]) is not bool for key in MEDIA_FLAGS)):
        raise ValueError('invalid media observations')
    return value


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
        self.failure_code = failure_code(error)
        self.reason, self.http_status, self.matrix_errcode = _classification(error)
        if isinstance(error, PhaseFailure):
            self.phase, self.reason, self.http_status, self.matrix_errcode = error.phase, error.reason, error.http_status, error.matrix_errcode
            self.failure_code = error.failure_code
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


def failure(error, phase, admission, evidence=None):
    classified = error if isinstance(error, PhaseFailure) else PhaseFailure(phase, error)
    method, route = ROUTES.get(classified.phase, (None, None))
    return {'result': 'FAIL', 'phase': classified.phase, 'reason': classified.reason,
            'method': method, 'route_template': route, 'http_status': classified.http_status,
            'matrix_errcode': classified.matrix_errcode, 'failure_code': classified.failure_code,
            'media_evidence': validate_evidence(evidence) if evidence is not None else empty_evidence(),
            **admission_fields(admission)}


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
            or set(value) != {'result', 'phase', 'reason', 'method', 'route_template', 'http_status', 'matrix_errcode', 'failure_code', 'media_evidence', 'admission', 'start_attempted'}
            or value['result'] != 'FAIL' or value['phase'] not in PHASES or value['reason'] not in REASONS
            or value['admission'] not in (*ADMISSIONS, 'unknown')
            or value['start_attempted'] is not admission_fields(value['admission'])['start_attempted']):
        raise ValueError('invalid diagnostic receipt')
    if (value['method'], value['route_template']) != ROUTES.get(value['phase'], (None, None)):
        raise ValueError('invalid diagnostic route template')
    if value['matrix_errcode'] is not None and (value['reason'] != 'HTTPError' or value['matrix_errcode'] not in MATRIX_ERRORS):
        raise ValueError('invalid Matrix diagnostic code')
    if value['failure_code'] is not None and (value['reason'] != 'RuntimeError' or allowed(value['failure_code'], FAILURE_CODES) is None):
        raise ValueError('invalid internal failure code')
    validate_evidence(value['media_evidence'])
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
        self.evidence = empty_evidence()

    def observe_call(self, record):
        self.evidence['call_status'] = allowed(record.get('status'), CALL_STATUSES)
        self.evidence['call_error'] = allowed(record.get('error'), SAFE_CALL_REASONS)
        self.evidence['call_answered'] |= record.get('answered') is True
        received = record.get('received_audio_bytes')
        self.evidence['received_pcm_observed'] |= type(received) is int and received > 0

    def observe_worker(self, event):
        kind = allowed(event.get('event'), WORKER_EVENTS)
        if kind is None:
            return
        self.evidence['worker_event'] = kind
        self.evidence['worker_' + kind] = True
        if kind == 'error':
            self.evidence['worker_reason'] = allowed(event.get('reason'), SAFE_CALL_REASONS)
            self.evidence['worker_phase'] = allowed(event.get('phase'), WORKER_PHASES)
            self.evidence['worker_failure_code'] = allowed(event.get('qa_failure_code'), FAILURE_CODES)
        elif kind == 'ended' and not self.evidence['worker_error']:
            self.evidence['worker_reason'] = allowed(event.get('reason'), SAFE_CALL_REASONS)

    def observe_media(self, recognized_a, recognized_b):
        self.evidence['recipient_recognized_a'] |= recognized_a is True
        self.evidence['caller_recognized_b'] |= recognized_b is True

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
