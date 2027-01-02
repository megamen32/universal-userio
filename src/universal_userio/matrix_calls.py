"""User-owned MatrixRTC voice calls, with durable admission and separate audio tracks.

The installed AgentCall speech/recording seam is reused without changing its
runtime. LiveKit is optional: importing UserIO never loads its native library.
"""
from __future__ import annotations

import asyncio
from dataclasses import replace
import hashlib
import json
import os
import re
from pathlib import Path
import sys
import stat
import threading
import time
from urllib.parse import quote
import urllib.request
import uuid

from .account_connections import ConnectorSecrets, _NoRedirect
from .contracts import InboxMessage
from .rust_core_binding import CoreBindingError, configured_read_evaluator, evaluate_result

ROOT = Path('/var/lib/universal-userio/matrix-calls')
MEMBER = 'org.matrix.msc3401.call.member'
RING = 'org.matrix.msc4075.rtc.notification'
# In-process authority; HTTP/MCP JSON cannot supply a server admission namespace.
_NOTICEPLACE_SCOPE_AUTHORITY = object()
CONTROL_CONFIG = Path('/etc/userio-containers/matrix-call-control.json')
FENCE_MARKER = '.noticeplace-matrix-generation'
FENCE_CLOSE_TYPE = 'noticeplace-matrix-close-fenced-v1'
FENCE_ADMISSION_TYPE = 'noticeplace-matrix-admission-fenced-v1'


def validate_control_route(value):
    """The explicit owner and socket are a matched pair, never independent hints."""
    allowed = (
        {"execution_host": "roomhacker-server-88", "socket_path": "/run/agentcall/primary88/control.sock"},
        {"execution_host": "roomhacker-server-100", "socket_path": "/run/agentcall/control.sock"},
    )
    if not isinstance(value, dict) or value not in allowed:
        raise ValueError("explicit private primary voice control route required")
    return value


def _private_control_metadata(metadata):
    return (stat.S_ISREG(metadata.st_mode) and metadata.st_uid in {0, os.geteuid()}
            and not metadata.st_mode & 0o077 and metadata.st_size <= 4096)


def read_private_control_route(path, metadata):
    if not _private_control_metadata(metadata):
        raise PermissionError("private control configuration required")
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as stream:
        if not _private_control_metadata(os.fstat(stream.fileno())):
            raise PermissionError("private control configuration required")
        raw = stream.read(4097)
        if len(raw) > 4096:
            raise PermissionError("control configuration exceeds limit")
    return validate_control_route(json.loads(raw))


def control_route(*, required=False):
    """Resolve private primary IPC; invalid configured routes never use local voice."""
    try:
        metadata=CONTROL_CONFIG.lstat()
    except FileNotFoundError:
        if not required:return None
        raise PermissionError('primary Matrix voice control is not configured') from None
    except OSError:
        raise PermissionError('primary Matrix voice control is not authorized') from None
    try:
        return read_private_control_route(CONTROL_CONFIG, metadata)
    except (OSError,ValueError,TypeError):
        raise PermissionError('primary Matrix voice control is not authorized') from None



def disconnected_status(status):
    # A local stop acknowledgement is not a remote terminal receipt.
    return 'unknown' if status in {'accepted', 'ringing', 'active'} else status


def settle_disconnected_call(record):
    record['status'] = disconnected_status(record.get('status'))
    if record['status'] == 'unknown':
        record['error'] = record.get('error') or 'voice_transport_outcome_unknown'
    return record


def terminal_update(record, voice_id, received, *, routed, max_pcm_bytes):
    """Only a terminal event of the explicitly bound worker may end this call."""
    if not voice_id or record.get('voice_call_id') != voice_id:
        return None
    if record.get('status') in {'completed', 'unanswered'}:
        return None
    update = {'status': 'completed' if record.get('answered') is True else 'unanswered'}
    if routed and type(received) is int and 0 <= received <= max_pcm_bytes and received % 2 == 0:
        update['received_audio_bytes'] = received
    return update


def _legacy_call_lifecycle(record, kind, bound, received, routed, max_pcm_bytes):
    status, answered = record['status'], record['answered']
    if kind == 'disconnect':
        return dict(status=disconnected_status(status), answered=answered)
    if kind == 'ended':
        update = terminal_update(record, record.get('voice_call_id') if bound else None,
                                 received, routed=routed, max_pcm_bytes=max_pcm_bytes)
        return dict(update, answered=answered) if update is not None else None
    if (not bound or status not in {'accepted','ringing','active'}
            or status == 'active' and kind == 'ringing'):
        return None
    return dict(status=kind, answered=answered or kind == 'active')


def _call_lifecycle(record, kind, voice_id, received, *, routed, max_pcm_bytes, evaluate):
    bound = bool(voice_id and record.get('voice_call_id') == voice_id)
    if evaluate is None:  # explicit Python rollback, REMOVE_AFTER 2027-03-07
        return _legacy_call_lifecycle(record, kind, bound, received, routed, max_pcm_bytes)
    result = evaluate_result(evaluate, 'matrix.call_lifecycle', {
        'status': record['status'], 'answered': record['answered'], 'kind': kind,
        'bound': bound, 'routed': routed, 'received': received, 'max_pcm_bytes': max_pcm_bytes,
    })
    if (type(result) is not dict or set(result) != {
            'action','status','answered','received_audio_bytes'}
            or result['action'] not in {'ignore','apply'}
            or type(result['answered']) is not bool):
        raise CoreBindingError()
    current, answered = record['status'], record['answered']
    status, new_answer, pcm = result['status'], result['answered'], result['received_audio_bytes']
    if result['action'] == 'ignore':
        if kind == 'disconnect' or status != current or new_answer is not answered or pcm is not None:
            raise CoreBindingError()
        return None
    # Guard the actual state/write effects against a malformed native plan.
    if kind == 'disconnect':
        if status != disconnected_status(current) or new_answer is not answered or pcm is not None:
            raise CoreBindingError()
    elif kind == 'ended':
        if (not bound or current in {'completed','unanswered'}
                or status != ('completed' if answered else 'unanswered') or new_answer is not answered
                or pcm is not None and (not routed or type(received) is not int or type(pcm) is not int
                                        or pcm != received or not 0 <= pcm <= max_pcm_bytes or pcm % 2)):
            raise CoreBindingError()
    elif (not bound or current not in {'accepted','ringing','active'}
            or current == 'active' and kind == 'ringing' or status != kind
            or new_answer is not (answered or kind == 'active') or pcm is not None):
        raise CoreBindingError()
    update = dict(status=status, answered=new_answer)
    if pcm is not None:
        update['received_audio_bytes'] = pcm
    return update


TERMINAL_DRAIN_SECONDS = 5


def request_json(url, token='', payload=None, method='GET'):
    request = urllib.request.Request(url, method=method,
        data=json.dumps(payload).encode() if payload is not None else None,
        headers={'Content-Type': 'application/json', **({'Authorization': 'Bearer '+token} if token else {})})
    with urllib.request.build_opener(_NoRedirect).open(request, timeout=12) as response:
        data = response.read(2*1024*1024+1)
    if len(data)>2*1024*1024: raise ValueError('Matrix response exceeds limit')
    return json.loads(data)


def fresh_answer(events, target, started, prior, rtc_url):
    return any(e.get('type') == MEMBER and e.get('sender') == target
        and e.get('event_id') not in prior and e.get('origin_server_ts', 0) >= started
        and e.get('content', {}).get('application') == 'm.call'
        and e.get('content', {}).get('expires', 0) > 0
        and any(f.get('type')=='livekit' and f.get('livekit_service_url','').rstrip('/')==rtc_url.rstrip('/')
                for f in e.get('content',{}).get('foci_preferred',[]) if isinstance(f,dict)) for e in events)


def _request_binding(user_id, account_ref, room_id, target, participants, request_scope):
    return dict(user_id=user_id, account_ref=account_ref, room_id=room_id, target=target,
                participants=sorted(participants) if participants is not None else None,
                request_scope=request_scope)


def _record_binding(record):
    return _request_binding(record['user_id'], record['account_ref'], record['room_id'],
                            record['target'], record.get('participants'), record.get('request_scope'))


def _unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError('duplicate receipt field')
    return result


def _claim_metadata(metadata):
    return (stat.S_ISREG(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o600
            and metadata.st_uid in {0, os.geteuid()} and metadata.st_nlink == 1
            and 0 < metadata.st_size <= 131072)


def _read_claim(path):
    try:
        folder = path.parent.lstat()
        info = path.lstat()
        if (not stat.S_ISDIR(folder.st_mode) or folder.st_mode & 0o077
                or folder.st_uid not in {0, os.geteuid()} or not _claim_metadata(info)):
            return None
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(descriptor, 'rb') as stream:
            opened = os.fstat(stream.fileno())
            if (not _claim_metadata(opened) or (opened.st_dev, opened.st_ino) != (info.st_dev, info.st_ino)):
                return None
            raw = stream.read(131073)
            if len(raw) > 131072:
                return None
        record = json.loads(raw, object_pairs_hook=_unique_object)
        return record if isinstance(record, dict) else None
    except (OSError, ValueError):
        return None


def _store_mount_is_rw(path):
    """An exact writable mountpoint is a guard, not proof of persistent volume type."""
    device = path.stat().st_dev
    dev = f'{os.major(device)}:{os.minor(device)}'
    matches = []
    for line in Path('/proc/self/mountinfo').read_text().splitlines():
        left, separator, right = line.partition(' - ')
        fields, filesystem = left.split(), right.split()
        if separator and len(fields) >= 6 and len(filesystem) >= 3:
            if fields[2] == dev and fields[4] == str(path):
                matches.append('rw' in fields[5].split(',') and 'rw' in filesystem[2].split(','))
    return matches == [True]


def _marker_metadata(metadata):
    return (stat.S_ISREG(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o600
            and metadata.st_uid in {0, os.geteuid()} and metadata.st_nlink == 1
            and metadata.st_size == 33)


def _generation_proof(root, generation, marker_name=FENCE_MARKER, channel='Matrix'):
    """Read only a pre-provisioned private marker from the existing call store."""
    if not isinstance(generation, str) or not re.fullmatch(r'[0-9a-f]{32}', generation):
        raise PermissionError(f'{channel} fenced store generation is not authorized')
    try:
        if root.resolve(strict=True) != root.absolute():
            raise ValueError('symlinked store')
        parent = root.parent.lstat()
        if not stat.S_ISDIR(parent.st_mode) or parent.st_mode & 0o022 or parent.st_uid not in {0, os.geteuid()}:
            raise ValueError('invalid store parent')
        if not _store_mount_is_rw(root.parent):
            raise ValueError('store parent mount unavailable')
        descriptor = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            metadata = os.fstat(descriptor)
            if metadata.st_uid not in {0, os.geteuid()} or metadata.st_mode & 0o077:
                raise ValueError('private call store required')
            marker_info = os.stat(marker_name, dir_fd=descriptor, follow_symlinks=False)
            if not _marker_metadata(marker_info):
                raise ValueError('invalid store generation marker')
            marker = os.open(marker_name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=descriptor)
            with os.fdopen(marker, 'rb') as stream:
                info = os.fstat(stream.fileno())
                if (not _marker_metadata(info)
                        or (info.st_dev, info.st_ino) != (marker_info.st_dev, marker_info.st_ino)
                        or stream.read(34) != (generation+'\n').encode('ascii')):
                    raise ValueError('invalid store generation marker')
                return (parent.st_dev, parent.st_ino, metadata.st_dev, metadata.st_ino,
                        info.st_dev, info.st_ino)
        finally:
            os.close(descriptor)
    except (OSError, ValueError, RuntimeError):
        raise PermissionError(f'{channel} fenced store generation is not authorized') from None


def _sync_directory(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def _sync_claim(folder):
    # Both admission and negative closure must survive a crash before any
    # external call or safe-fallback receipt can escape.
    for path in (folder, folder.parent, folder.parent.parent):
        _sync_directory(path)


def _write_closure(folder, receipt):
    temporary = folder/('.closed-'+uuid.uuid4().hex)
    with temporary.open('x') as output:
        os.chmod(temporary, 0o600)
        json.dump(receipt, output, ensure_ascii=False)
        output.flush()
        os.fsync(output.fileno())
    temporary.replace(folder/'closed.json')


def _close_claim(root, active, validate_generation, expected, result, record_binding):
    """Compete with admission for the same retained, generation-bound directory."""
    call_id, binding = expected['call_id'], expected['binding']
    store_generation = expected['store_generation']
    proof = validate_generation(store_generation)
    folder = root/call_id
    try:
        folder.mkdir(mode=0o700)
    except FileExistsError:
        # The same exclusive directory is the cross-manager admission
        # claim. A crash during either claim is ambiguity, not absence.
        pass
    else:
        try:
            _write_closure(folder, expected)
        except OSError:
            return result
    if (folder/'call.json').exists():
        if (folder/'closed.json').exists():
            return result
        record = _read_claim(folder/'call.json')
        if record is None or record.get('call_id') != call_id or record.get('status') not in (
                'accepted','ringing','active','failed','unknown','completed','unanswered'):
            return result
        try:
            owned_binding = record_binding(record)
        except (KeyError, TypeError):
            return result
        if owned_binding != binding:
            raise ValueError('call request conflict')
        if 'store_generation' not in record:
            return result
        if record['store_generation'] != store_generation:
            raise ValueError('call request generation conflict')
        validate_generation(store_generation, proof)
        status = record['status']
        if status in ('accepted','ringing','active') and call_id not in active:
            status = 'unknown'
        return dict(result, outcome='call_exists', status=status)
    closed = _read_claim(folder/'closed.json')
    if (closed is None or set(closed) != set(expected) or
            closed.get('schema') != expected['schema'] or
            not isinstance(closed.get('binding'), dict) or
            set(closed['binding']) != set(binding)):
        return result
    if closed != expected:
        raise ValueError('call request conflict')
    try:
        # Repeated closes also complete the durability check; a previous
        # writer may have failed after renaming but before directory fsync.
        _sync_claim(folder)
    except OSError:
        return result
    validate_generation(store_generation, proof)
    return dict(result, outcome='closed_without_admission', safe_to_fallback=True)


class MatrixCalls:
    def __init__(self, service, root=None):
        self.service = service
        self.root = Path(root or ROOT)
        self.lock = threading.RLock()
        self.active = {}

    def get(self, call_id, user_id):
        with self.lock:
            call_id = str(uuid.UUID(call_id))
            try: record = json.loads((self.root/call_id/'call.json').read_text())
            except FileNotFoundError: raise KeyError('call not found') from None
            if record['user_id'] != user_id: raise KeyError('call not found')
            if record['status'] in {'accepted','ringing','active'} and call_id not in self.active:
                record['status'] = 'unknown'
            return record

    def stop(self, call_id, user_id):
        with self.lock:
            record = self.get(call_id, user_id)
            stop = self.active.get(record['call_id'])
            if stop:
                record['stop_requested'] = True
                self._save(record)
                # Signal only after durable acknowledgement. The active event
                # also keeps subsequent worker snapshots from erasing it.
                stop.set()
            return record

    def validate_generation(self, generation, previous=None):
        proof = _generation_proof(self.root, generation)
        if previous is not None and proof != previous:
            raise PermissionError('Matrix fenced store generation changed')
        return proof

    def get_fenced(self, call_id, user_id, generation, proof):
        with self.lock:
            self.validate_generation(generation, proof)
            call_id = str(uuid.UUID(call_id))
            folder = self.root/call_id
            path = folder/'call.json'
            if not path.exists():
                raise KeyError('call not found')
            record = _read_claim(path)
            if ((folder/'closed.json').exists() or record is None or record.get('call_id') != call_id
                    or record.get('user_id') != user_id
                    or record.get('status') not in ('accepted','ringing','active','failed','unknown','completed','unanswered')
                    or type(record.get('answered')) is not bool or type(record.get('acknowledged')) is not bool):
                raise ValueError('call request conflict')
            if record.get('store_generation') != generation:
                raise ValueError('call request generation conflict')
            if record['status'] in ('accepted','ringing','active') and call_id not in self.active:
                record['status'] = 'unknown'
            return record

    def close_noticeplace(self, *, user_id, account_ref, room_id, target, request_id,
                          store_generation=None, participants=None, request_scope=None,
                          _scope_authority=None):
        """Fence an exact Notice Place admission, never stop or originate a call."""
        if _scope_authority is not _NOTICEPLACE_SCOPE_AUTHORITY:
            raise PermissionError('call closure scope is server-controlled')
        if not self.service._store.capability_enabled('send', user_id=user_id):
            raise PermissionError('send capability disabled')
        if not (16 <= len(request_id) <= 128 and room_id.startswith('!') and target.startswith('@')):
            raise ValueError('invalid Notice Place call identity')
        if not any(a['id'] == account_ref and a['provider'] == 'matrix' and a['enabled']
                   for a in self.service._store.accounts(user_id=user_id)):
            raise KeyError('Matrix account not found')
        if (request_scope is None) != (participants is None):
            raise ValueError('invalid server call request scope')
        call_id = str(uuid.uuid5(uuid.NAMESPACE_URL, (request_scope or user_id)+'\0'+request_id))
        binding = _request_binding(user_id, account_ref, room_id, target, participants, request_scope)
        expected = dict(schema=FENCE_CLOSE_TYPE, call_id=call_id,
                        request_id=request_id, binding=binding, store_generation=store_generation)
        result = dict(call_id=call_id, request_id=request_id, channel='matrix',
                      account_ref=account_ref, room_id=room_id, target=target,
                      receipt_type=FENCE_CLOSE_TYPE, store_generation=store_generation,
                      outcome='unknown', safe_to_fallback=False)
        with self.lock:
            return _close_claim(self.root, self.active, self.validate_generation,
                                expected, result, _record_binding)

    def start(self, *, user_id, account_ref, room_id, target, purpose, request_id,
              greeting='', max_seconds=120, confirm=False, agent_context=None,
              participants=None, require_direct_room=False, request_scope=None, _scope_authority=None, _fence_generation=None,
              _fence_proof=None):
        if ((request_scope is not None or _fence_generation is not None or _fence_proof is not None)
                and _scope_authority is not _NOTICEPLACE_SCOPE_AUTHORITY):
            raise PermissionError('call request scope is server-controlled')
        if _fence_proof is not None and _fence_generation is None:
            raise PermissionError('Matrix fenced store generation is not authorized')
        proof = (self.validate_generation(_fence_generation, _fence_proof)
                 if _fence_generation is not None else None)
        route=control_route(required=request_scope is not None)
        if confirm is not True: raise ValueError('explicit call confirmation required')
        if not self.service._store.capability_enabled('send', user_id=user_id):
            raise PermissionError('send capability disabled')
        if user_id != self.service._store.default_user_id and agent_context:
            raise PermissionError('Matrix voice context is server-controlled')
        if not (room_id.startswith('!') and target.startswith('@') and purpose.strip()):
            raise ValueError('Matrix room, recipient and call purpose required')
        if not (16 <= len(request_id) <= 128 and len(purpose) <= 12000 and len(greeting) <= 1000
                and type(max_seconds) is int and 30 <= max_seconds <= 600):
            raise ValueError('invalid call bounds')
        account = next((a for a in self.service._store.accounts(user_id=user_id)
                        if a['id'] == account_ref and a['provider'] == 'matrix' and a['enabled']), None)
        if not account: raise KeyError('Matrix account not found')
        secret = ConnectorSecrets().load(account['credential_ref'], user_id=user_id, provider='matrix')
        identity = request_json(secret['homeserver']+'/_matrix/client/v3/account/whoami', secret['access_token'])
        if identity.get('user_id') != secret['matrix_user_id']: raise ValueError('Matrix identity changed')
        if require_direct_room:
            participants = [identity['user_id'], target]
        if participants is not None:
            if (not isinstance(participants,list) or len(participants)!=2 or len(set(participants))!=2
                    or set(participants)!={identity.get('user_id'),target}):
                raise ValueError('Matrix policy participants mismatch')
            members=request_json(secret['homeserver']+'/_matrix/client/v3/rooms/'+quote(room_id,safe='')+'/joined_members',secret['access_token'])
            if not isinstance(members.get('joined'),dict) or set(members['joined'])!=set(participants):
                raise PermissionError('Matrix policy room membership mismatch')
        display_account = next((a['id'] for a in self.service._store.accounts(user_id=user_id)
                                if a['provider']=='matrix' and a['enabled'] and a['display_name']==target), account_ref)
        ai_settings = self.service._store.ai_settings(user_id=user_id)
        effective_agent_context = (
            {'call_mode':'incoming_guest'} if user_id != self.service._store.default_user_id
            else dict(agent_context) if agent_context is not None
            else {'call_mode':'incoming'}
        )
        config = {'user_id': user_id, 'account_ref': account_ref, 'history_account_ref':display_account, 'room_id': room_id,
                  'target': target, 'purpose': purpose, 'greeting': greeting, 'max_seconds': max_seconds,
                  **({'voice_model': ai_settings['model']} if isinstance(ai_settings, dict) and ai_settings.get('model') else {}),
                  **({'agent_context':effective_agent_context} if effective_agent_context else {})}
        if route is not None:config['control_route']=route
        if participants is not None:config['participants']=sorted(participants)
        if request_scope is not None:
            if participants is None or not isinstance(request_scope,str) or not request_scope:
                raise ValueError('invalid server call request scope')
            config['request_scope']=request_scope
        if _fence_generation is not None:config['store_generation'] = _fence_generation
        call_id = str(uuid.uuid5(uuid.NAMESPACE_URL, (request_scope or user_id)+'\0'+request_id))
        fingerprint = hashlib.sha256(json.dumps(config, sort_keys=True).encode()).hexdigest()
        # Same request after a restart returns its receipt; it never rings twice.
        with self.lock:
            if _fence_generation is not None:
                self.validate_generation(_fence_generation, proof)
            else:
                self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
            folder = self.root/call_id
            if (folder/'call.json').exists():
                try:
                    record = (self.get_fenced(call_id, user_id, _fence_generation, proof)
                              if _fence_generation is not None else self.get(call_id, user_id))
                except KeyError:
                    raise ValueError('call request conflict') from None
                if record['fingerprint'] != fingerprint: raise ValueError('call request conflict')
                return record
            if (folder/'closed.json').exists():
                closure = _read_claim(folder/'closed.json')
                expected = dict(schema=FENCE_CLOSE_TYPE, call_id=call_id, request_id=request_id,
                                binding=_record_binding(config), store_generation=_fence_generation)
                if closure != expected:
                    raise ValueError('call request conflict')
                raise ValueError('call request closed')
            if self.active: raise ValueError('another Matrix voice call is active')
            try:
                folder.mkdir(mode=0o700)
            except FileExistsError:
                raise ValueError('call request conflict') from None
            record = dict(config, call_id=call_id, fingerprint=fingerprint, status='accepted',
                          answered=False, acknowledged=False, received_audio_bytes=0, created_at=time.time())
            self._save(record)
            if _fence_generation is not None:
                _sync_claim(folder)
                self.validate_generation(_fence_generation, proof)
            stop = threading.Event()
            self.active[call_id] = stop
            voice_ai = ({'endpoint': ai_settings['endpoint'], 'model': ai_settings['model'],
                         'token': ai_settings['token']} if isinstance(ai_settings, dict) else None)
            threading.Thread(target=self._run, args=(record, secret, identity, stop, voice_ai), daemon=True).start()
        return record.copy()

    def _save(self, record):
        with self.lock:
            stop = self.active.get(record['call_id'])
            if stop is not None and stop.is_set():
                record['stop_requested'] = True
            folder = self.root/record['call_id']
            temporary = folder/('.call-'+uuid.uuid4().hex)
            with temporary.open('x') as output:
                os.chmod(temporary, 0o600)
                json.dump(record, output, ensure_ascii=False); output.flush(); os.fsync(output.fileno())
            temporary.replace(folder/'call.json')

    def _emit(self, record, body, direction='system', suffix='status'):
        label = next((a['display_name'] for a in self.service._store.accounts(user_id=record['user_id'])
                      if a['id']==record['account_ref']), record['target'])
        return self.service.receive(InboxMessage(
            record['history_account_ref'], 'matrixcall-'+record['call_id']+'-'+suffix,
            record.get('voice_call_id',record['call_id']), body, time.time(), peer_id=record['room_id'],
            sender_name=label, conversation_kind='direct', direction=direction, reconciliation=True),
            route_id='matrix-read-only', user_id=record['user_id'], account_ref=record['history_account_ref'])

    def _run(self, record, secret, identity, stop, voice_ai=None):
        try: asyncio.run(self._call(record, secret, identity, stop, voice_ai))
        except Exception as error:
            # Provider responses may contain credentials; retain only the error class.
            if record['status'] not in {'completed','unanswered'}:
                record['status'] = 'unknown' if isinstance(error, CoreBindingError) else 'failed'
            record['error'] = record.get('error') or type(error).__name__
            self._emit(record, 'Не удалось завершить Matrix-звонок. Запись сохранена, если звук поступал.', suffix='error')
        finally:
            with self.lock:
                self._save(record)
                self.active.pop(record['call_id'], None)

    # REMOVE_AFTER 2027-03-07: retire the Python Matrix-specific call orchestration loop behind the common Rust lifecycle and adapter;
    # preserve member/pair authorization, encrypted RTC, generation fences and terminal proof.
    async def _call(self, record, secret, identity, stop, voice_ai=None):
        # The existing voice service launches the fixed worker in its own
        # finite budget and effective environment. No voice settings live here.
        from .call_audio import ARCHIVE, MAX_RECORDING_PCM_BYTES, recorded_track_bytes

        evaluate = configured_read_evaluator()
        route = record.get('control_route')
        try:
            reader, writer = await asyncio.open_unix_connection(record.get('control_route',{}).get('socket_path','/run/agentcall/control.sock'), limit=65536)
        except ConnectionRefusedError:
            # No control connection exists and no request bytes have been sent.
            record.update(admission='not_admitted', admission_reason='control_connect_refused')
            raise
        request = {'action':'matrix_transport','call':record,'account':secret,'identity':identity,
                   'rtc_auth_url':os.environ['USERIO_MATRIX_RTC_AUTH_URL']}
        if voice_ai is not None:
            request['voice_ai'] = voice_ai
        writer.write(json.dumps(request,ensure_ascii=False).encode()+b'\n')
        await writer.drain()
        if route:
            record['recording_host'] = route['execution_host']
        try:
            transcripts = {'caller':[], 'assistant':[]}
            closing_input = False
            async def consume():
                while True:
                    line = await reader.readline()
                    if not line: break
                    event = json.loads(line)
                    if event.get('ok') is False: raise RuntimeError('voice service refused Matrix transport')
                    kind = event.get('event')
                    try:
                        voice_id = str(uuid.UUID(event['callId'])) if event.get('callId') else None
                    except (ValueError, TypeError, AttributeError):
                        if kind == 'ended': continue
                        raise
                    if voice_id and kind != 'ended':
                        if record.get('voice_call_id') not in (None, voice_id):
                            continue
                        record['voice_call_id'] = voice_id
                    if kind == 'matrix_crypto':
                        if closing_input:
                            continue  # The stop EOF closed only this input; keep reading terminal events.
                        from .matrix_rtc_crypto import CryptoControl
                        try:
                            result = await asyncio.to_thread(CryptoControl(request).handle, event)
                        except Exception as error:
                            result = {'type':'matrix_crypto_result', 'request_id':event.get('request_id'),
                                      'error':type(error).__name__}
                        if not closing_input:
                            writer.write((json.dumps(result)+'\n').encode()); await writer.drain()
                        continue  # Media keys never enter call receipts or history.
                    if kind in {'ringing','active','ended'}:
                        update = _call_lifecycle(record, kind, voice_id, event.get('received_audio_bytes'),
                                                 routed=bool(route), max_pcm_bytes=MAX_RECORDING_PCM_BYTES,
                                                 evaluate=evaluate)
                        if update is None:
                            continue
                        record.update(update)
                        if kind != 'ended':
                            self._emit(record,'ИИ-звонок через Matrix: '+('разговор начат' if kind=='active' else 'ожидаю ответа'),suffix=kind)
                    elif kind == 'transcript_final':
                        remote = event.get('speaker') == 'remote'
                        text = str(event.get('text') or '').strip()
                        if text:
                            if remote and any(phrase in text.lower() for phrase in ('я услышал','да, слышу','да слышу','я тебя слышу','я вас слышу','подтверждаю','принял уведомление')):
                                record['acknowledged'] = True
                            transcripts['caller' if remote else 'assistant'].append(text)
                            self._emit(record,('Собеседник: ' if remote else 'ИИ: ')+text,
                                'incoming' if remote else 'outgoing',suffix='turn-'+str(sum(map(len,transcripts.values()))))
                    elif kind == 'acknowledged': record['acknowledged'] = True
                    elif kind == 'error':
                        reason = str(event.get('reason') or '')
                        record['warning' if event.get('recoverable') is True else 'error'] = reason if reason.isidentifier() and len(reason)<80 else 'voice_transport_error'
                    self._save(record)
            consumer = asyncio.create_task(consume())
            deadline = time.monotonic()+record['max_seconds']+240
            while not consumer.done() and not stop.is_set() and time.monotonic()<deadline:
                await asyncio.sleep(.25)
            try:
                if not consumer.done():
                    closing_input = True
                    # The private Unix control protocol stops its owned worker
                    # on input EOF. Do not close the receiving side before the
                    # worker can finalize its terminal receipt.
                    if writer.can_write_eof():
                        try: writer.write_eof()
                        except (BrokenPipeError, ConnectionResetError): pass
                    else:
                        writer.close()
                    try: await asyncio.wait_for(consumer, timeout=TERMINAL_DRAIN_SECONDS)
                    except asyncio.TimeoutError:
                        consumer.cancel()
                        await asyncio.gather(consumer, return_exceptions=True)
                else:
                    await consumer
            except (BrokenPipeError, ConnectionResetError):
                pass  # No terminal evidence is handled below, not inferred from EOF.
            record.update(_call_lifecycle(record, 'disconnect', None, None,
                                          routed=bool(route), max_pcm_bytes=MAX_RECORDING_PCM_BYTES,
                                          evaluate=evaluate))
            if record['status'] == 'unknown':
                record['error'] = record.get('error') or 'voice_transport_outcome_unknown'
            if record['status'] == 'unknown':
                self._emit(record, 'Не удалось подтвердить завершение Matrix-звонка.', suffix='error')
                return
            if not route and record.get('voice_call_id'):
                folder = ARCHIVE/record['voice_call_id']
                record['received_audio_bytes'] = recorded_track_bytes(record['voice_call_id'], 'caller')
                path = folder/'live-transcript.json'
                if folder.is_dir():
                    path.write_text(json.dumps({k:'\n'.join(v) for k,v in transcripts.items()},ensure_ascii=False))
                    os.chmod(path,0o600)
            self._emit(record,'Звонок завершён через Matrix',suffix='ended')
        finally:
            writer.close()
            try: await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError): pass



def calls_for(service):
    # One manager per service, independent of HTTP/MCP request lifetime.
    with service._manual_send_lock:
        manager = getattr(service,'_matrix_calls',None)
        if manager is None:
            manager = service._matrix_calls = MatrixCalls(service)
    return manager


def noticeplace_call(service, user_id, payload):
    from .noticeplace_calls import noticeplace_call as deliver
    return deliver(service, user_id, payload, channel='matrix')
