"""One disposable Matrix-to-Matrix worker media acceptance, no production routes."""
from __future__ import annotations

import asyncio
import base64
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import signal
import sys
import tempfile
import threading
import time
from urllib.parse import quote
import uuid

from fixture import (AUTH, DEVICES, DOMAIN, FRAME, MATRIX, RATE, SFU, USERS,
                     authorize_grant, probe, recognize, require_binding, require_members,
                     require_namespace, require_room, require_room_state, RTC_MEMBER,
                     UNRELATED_STATE, rtc_member_power, require_rtc_power)
from qa_diagnostic import Progress, PhaseFailure, at_phase, failure, admission_fields
from native_core_preflight import require_native_core
from universal_userio import matrix_calls
from universal_userio.matrix_calls import MEMBER, RING, request_json

API = '/_matrix/client/v3'


def request(method, path, token='', data=None, *, phase):
    return at_phase(phase, request_json, MATRIX + path, token, data, method)


def wait_ready():
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        try:
            request('GET', '/_matrix/client/versions', phase='service_readiness')
            request_json('http://127.0.0.1:18766/')
            return
        except Exception:
            # LiveKit root returns plain text on some versions. Verify HTTP status separately.
            from urllib.request import build_opener
            from universal_userio.account_connections import _NoRedirect
            try:
                request('GET', '/_matrix/client/versions', phase='service_readiness')
                with build_opener(_NoRedirect).open('http://127.0.0.1:18766/', timeout=2) as response:
                    if response.status == 200:
                        return
            except Exception:
                pass
        time.sleep(.5)
    raise RuntimeError('local_services_not_ready')


def register(alias):
    data = request('POST', API + '/register', phase='register_' + alias, data={
        'username': 'qa-' + alias, 'password': secrets.token_urlsafe(32),
        'auth': {'type': 'm.login.dummy'}, 'device_id': DEVICES[alias]})
    if data['user_id'] != USERS[alias] or data['device_id'] != DEVICES[alias]:
        raise PermissionError('synthetic_registration_mismatch')
    identity = request('GET', API + '/account/whoami', data['access_token'], phase='whoami_' + alias)
    if identity.get('user_id') != USERS[alias] or identity.get('device_id') != DEVICES[alias]:
        raise PermissionError('synthetic_whoami_mismatch')
    return data['access_token']


def bearer(room, identity, key):
    """Finite, QA-room-only LiveKit access token, signed with ephemeral key."""
    def encode(data):
        return base64.urlsafe_b64encode(data).rstrip(b'=')
    def part(data):
        return encode(json.dumps(data, separators=(',', ':')).encode())
    now = int(time.time())
    body = b'.'.join((part({'alg': 'HS256', 'typ': 'JWT'}), part({
        'iss': 'qa', 'sub': identity, 'nbf': now - 5, 'exp': now + 120,
        'video': {'roomJoin': True, 'room': room, 'canPublish': True,
                  'canSubscribe': True, 'canPublishData': False}})))
    return (body + b'.' + encode(hmac.digest(key.encode(), body, 'sha256'))).decode()


def auth_server(room, key):
    def verify_openid(access):
        # Never use an address from the supplied token, only this fixed listener.
        return request('GET', '/_matrix/federation/v1/openid/userinfo?access_token='
                       + quote(access, safe=''), phase='openid_verify')['sub']

    class Auth(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            try:
                length = int(self.headers.get('Content-Length', '0'))
                if self.path != '/sfu/get' or not 0 < length <= 8192:
                    raise PermissionError('bad_auth_request')
                payload = json.loads(self.rfile.read(length))
                identity = authorize_grant(payload, room, verify_openid)
                data = json.dumps({'url': SFU, 'jwt': bearer(room, identity, key)}).encode()
            except Exception:
                self.send_response(403)
                self.end_headers()
                return
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
    return ThreadingHTTPServer(('127.0.0.1', 18769), Auth)


def state_path(room, alias):
    return API + '/rooms/' + quote(room, safe='') + '/state/' + MEMBER + '/' + quote(
        '_' + USERS[alias] + '_' + DEVICES[alias] + '_m.call', safe='')


def members(room, token):
    return request('GET', API + '/rooms/' + quote(room, safe='') + '/joined_members', token, phase='room_membership')['joined']


def configure_rtc_power(room, a, b):
    if MEMBER != RTC_MEMBER:
        raise PermissionError('isolated_rtc_event_mismatch')
    require_room(room)
    require_members(members(room, a))
    require_members(members(room, b))
    path = API + '/rooms/' + quote(room, safe='')
    require_room_state(request('GET', path + '/state', a, phase='room_state_before'))
    power = path + '/state/m.room.power_levels/'
    original = request('GET', power, a, phase='room_power_before')
    expected = rtc_member_power(original)
    request('PUT', power, a, expected, phase='room_power_override')
    for token in (a, b):
        require_rtc_power(request('GET', power, token, phase='room_power_readback'), expected)
    # B may write the one RTC state event, not arbitrary room state.
    try:
        request('PUT', path + '/state/' + UNRELATED_STATE + '/qa', b,
                {'fixture': True}, phase='unrelated_state_denial')
    except PhaseFailure as error:
        if error.http_status == 403 and error.matrix_errcode == 'M_FORBIDDEN':
            return
        raise
    raise PermissionError('unrelated_room_state_was_permitted')


async def recipient(room, token, stop, recognized):
    try:
        return await recipient_media(room, token, stop, recognized)
    except Exception as error:
        raise PhaseFailure('recipient_media', error) from None


async def recipient_media(room, token, stop, recognized):
    from livekit import rtc
    path = API + '/rooms/' + quote(room, safe='')
    # Wait for the real ring from A, addressed only to B.
    deadline = time.monotonic() + 50
    while time.monotonic() < deadline:
        history = await asyncio.to_thread(request, 'GET', path + '/messages?dir=b&limit=20', token, phase='recipient_ring_history')
        if any(e.get('type') == RING and e.get('sender') == USERS['a']
               and e.get('content', {}).get('m.mentions', {}).get('user_ids') == [USERS['b']]
               for e in history.get('chunk', [])):
            break
        await asyncio.sleep(.25)
    else:
        raise RuntimeError('real_matrix_ring_missing')
    require_members(await asyncio.to_thread(members, room, token))
    oid = await asyncio.to_thread(request, 'POST', API + '/user/' + quote(USERS['b'], safe='') + '/openid/request_token', token, {}, phase='recipient_openid')
    grant = await asyncio.to_thread(at_phase, 'recipient_sfu_grant', request_json, AUTH + '/sfu/get', '',
                                    {'room': room, 'openid_token': oid, 'device_id': DEVICES['b']}, 'POST')
    if grant['url'] != SFU:
        raise PermissionError('isolated_sfu_required')
    media = rtc.Room()
    source = rtc.AudioSource(RATE, 1, queue_size_ms=200)
    tasks = []
    joined = False
    captured = bytearray()

    @media.on('track_subscribed')
    def subscribed(track, pub, participant):
        if track.kind != rtc.TrackKind.KIND_AUDIO or participant.identity != USERS['a'] + ':' + DEVICES['a']:
            return

        async def receive():
            stream = rtc.AudioStream(track, sample_rate=RATE, num_channels=1, frame_size_ms=20)
            try:
                async for event in stream:
                    if recognized.is_set():
                        break
                    captured.extend(bytes(event.frame.data))
                    if len(captured) > RATE * 2 * 30:
                        raise RuntimeError('qa_receive_budget_exceeded')
                    if len(captured) >= RATE * 2 and recognize(bytes(captured), 'a'):
                        recognized.set()
                        break
            finally:
                await stream.aclose()
        tasks.append(asyncio.create_task(receive()))

    try:
        await media.connect(grant['url'], grant['jwt'], rtc.RoomOptions(connect_timeout=15))
        await media.local_participant.publish_track(rtc.LocalAudioTrack.create_audio_track('qa', source),
            rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_MICROPHONE))
        await asyncio.to_thread(request, 'PUT', state_path(room, 'b'), token, {
            'application': 'm.call', 'call_id': '', 'device_id': DEVICES['b'], 'expires': 90000,
            'foci_preferred': [{'type': 'livekit', 'livekit_service_url': AUTH, 'livekit_alias': room}],
            'focus_active': {'focus_selection': 'oldest_membership', 'type': 'livekit'},
            'm.call.intent': 'audio', 'membershipID': str(uuid.uuid4()), 'scope': 'm.room'}, phase='recipient_membership')
        joined = True
        pcm = probe('b')
        while not stop.is_set():
            for task in tasks:
                if task.done():
                    await task
            for offset in range(0, len(pcm), FRAME * 2):
                if stop.is_set():
                    break
                await source.capture_frame(rtc.AudioFrame(pcm[offset:offset + FRAME * 2], RATE, 1, FRAME))
                await asyncio.sleep(.02)
        if not recognized.is_set():
            raise RuntimeError('caller_probe_not_recognized')
        return len(captured)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        try:
            try:
                await media.disconnect()
            finally:
                await source.aclose()
        finally:
            if joined:
                await asyncio.to_thread(request, 'PUT', state_path(room, 'b'), token, {}, phase='recipient_leave')


async def voice_control(reader, writer, root, room, progress):
    process = None
    try:
        line = await reader.readline()
        payload = json.loads(line)
        require_binding(payload, room, os.environ.get('QA_NAMESPACE'))
        if payload.get('action') != 'matrix_transport' or payload.get('rtc_auth_url') != AUTH:
            raise PermissionError('isolated_voice_action_required')
        env = {'PATH': os.environ['PATH'], 'PYTHONPATH': '/opt/userio/src',
               'QA_NAMESPACE': os.environ['QA_NAMESPACE'], 'QA_ROOM': room, 'QA_ROOT': str(root),
               'USERIO_MATRIX_RTC_AUTH_URL': AUTH, 'AGENTCALL_TTS_PHONE_FALLBACK': '0'}
        process = await asyncio.create_subprocess_exec(sys.executable, str(Path(__file__).with_name('worker.py')),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL, env=env)
        process.stdin.write(line)
        await process.stdin.drain()

        async def forward():
            while data := await process.stdout.readline():
                event = json.loads(data)
                if event.get('event') not in {'prepared', 'ringing', 'active', 'ended', 'error'}:
                    raise RuntimeError('unexpected_worker_event')
                progress.observe_worker(event)
                writer.write(data)
                await writer.drain()
        output = asyncio.create_task(forward())
        eof = asyncio.create_task(reader.read())
        completion = asyncio.create_task(process.wait())
        try:
            done, _ = await asyncio.wait({eof, completion, output}, return_when=asyncio.FIRST_COMPLETED)
            if output in done:
                await output
            if eof in done and process.returncode is None:
                process.send_signal(signal.SIGTERM)
            if await asyncio.wait_for(completion, 20) != 0:
                raise RuntimeError('qa_worker_failed')
            await output
        finally:
            for task in (eof, output, completion):
                if not task.done():
                    task.cancel()
            await asyncio.gather(eof, output, completion, return_exceptions=True)
    finally:
        if process is not None and process.returncode is None:
            process.kill()
            await process.wait()
        writer.close()
        await writer.wait_closed()


async def scenario(root, room, a, b, progress):
    from universal_userio.account_connections import ConnectorSecrets
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    sock = str(root / 'qa.sock')
    server = await asyncio.start_unix_server(lambda r, w: voice_control(r, w, root, room, progress), sock)
    # This route override exists only in this throwaway process. Never touches /run/agentcall.
    matrix_calls.ROOT = root / 'calls'
    matrix_calls.control_route = lambda **_: {'execution_host': 'isolated-matrix-qa', 'socket_path': sock}
    store = SQLiteUserIOStore(root / 'userio.sqlite')
    owner = store.owner()
    uid = owner.user_id
    service = UserIOService(store, object(), object())
    for cap in ('send', 'read'):
        store.set_user_capability(cap, True, user_id=uid)
    credential = ConnectorSecrets().save({'provider': 'matrix', 'user_id': uid,
        'homeserver': MATRIX, 'access_token': a, 'matrix_user_id': USERS['a']})
    store.register_account(account_id='matrix:qa-a', provider='matrix', display_name=USERS['a'],
        can_read=True, can_reply=True, credential_ref=credential, user_id=uid)
    if {r['id'] for r in store.accounts(user_id=uid)} != {'matrix:qa-a'}:
        raise PermissionError('only_qa_account_required')
    dispatcher = UserIOToolDispatcher(store, service)

    async def call(action, args, phase):
        progress.enter(phase)
        result = await asyncio.to_thread(at_phase, phase, dispatcher.dispatch, 'userio.calls.matrix.' + action, args, principal=owner)
        if result.get('ok') is not True:
            raise RuntimeError('qa_dispatch_failed')
        record = result['call']
        progress.observe_call(record)
        return record

    def observe_media(current):
        # Inspect only bounded fixture proof; never retain its IDs or data in
        # the diagnostic. A file's existence alone is not evidence of B.
        verified_b = False
        try:
            with (root / 'worker-proof.json').open('rb') as source:
                raw = source.read(4097)
            if len(raw) <= 4096:
                proof = json.loads(raw)
                received = proof.get('received_pcm_bytes')
                verified_b = (proof.get('recognized_probe') == 'b' and proof.get('test_only') is True
                              and bool(current.get('voice_call_id'))
                              and proof.get('voice_call_id') == current.get('voice_call_id')
                              and type(received) is int and received > 0)
        except (OSError, ValueError, TypeError, AttributeError):
            pass
        progress.observe_media(recognized.is_set(), verified_b)

    args = {'account_ref': 'matrix:qa-a', 'room_id': room, 'target': USERS['b'],
            'purpose': 'Isolated two-bot media transport QA', 'request_id': 'qa-' + uuid.uuid4().hex,
            'confirm': True, 'max_seconds': 40}
    stop, recognized = asyncio.Event(), asyncio.Event()
    peer = asyncio.create_task(recipient(room, b, stop, recognized))
    call_id = None
    finished = False
    try:
        require_members(members(room, a))
        require_members(members(room, b))
        require_room_state(request('GET', API + '/rooms/' + quote(room, safe='') + '/state', a, phase='room_state_before'))
        progress.enter('caller_start')
        progress.record('attempted_unknown')
        start = await call('start', args, 'caller_start')
        call_id = start['call_id']
        if start['status'] != 'accepted':
            raise RuntimeError('qa_call_not_accepted')
        progress.record('accepted')
        duplicate = await call('start', args, 'caller_replay')
        if duplicate['call_id'] != call_id:
            raise RuntimeError('qa_duplicate_changed_call')
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            current = await call('get', {'call_id': call_id}, 'caller_poll')
            observe_media(current)
            if current['status'] in {'failed', 'unanswered', 'unknown', 'completed'}:
                raise RuntimeError('qa_call_ended_before_media_proof')
            if peer.done():
                await peer
                raise RuntimeError('qa_peer_ended_early')
            if current['status'] == 'active' and recognized.is_set() and (root / 'worker-proof.json').is_file():
                break
            await asyncio.sleep(.25)
        else:
            raise RuntimeError('qa_duplex_media_timeout')
        response = await call('stop', {'call_id': call_id}, 'caller_stop')
        if not response.get('stop_requested'):
            raise RuntimeError('qa_stop_not_acknowledged')
        # Keep the recipient in the SFU until the actual caller has ended.
        for _ in range(120):
            final = await call('get', {'call_id': call_id}, 'caller_poll')
            observe_media(final)
            if final['status'] not in {'accepted', 'ringing', 'active'}:
                break
            await asyncio.sleep(.25)
        proof = json.loads((root / 'worker-proof.json').read_text())
        if (final['status'] != 'completed' or not final['answered'] or final.get('error')
                or proof['voice_call_id'] != final.get('voice_call_id') or proof['recognized_probe'] != 'b'
                or final.get('received_audio_bytes', 0) <= 0):
            raise RuntimeError('qa_terminal_media_receipt_invalid')
        progress.record('completed')
        stop.set()
        peer_bytes = await asyncio.wait_for(peer, 10)
        replay = await call('start', args, 'caller_replay')
        if replay['call_id'] != call_id or replay['status'] != 'completed':
            raise RuntimeError('qa_terminal_duplicate_changed')
        state = request('GET', API + '/rooms/' + quote(room, safe='') + '/state', a, phase='room_state_after')
        if any(e.get('type') == MEMBER and e.get('content') for e in state):
            raise RuntimeError('qa_stale_call_membership')
        require_members(members(room, a))
        finished = True
        print(json.dumps({'result': 'PASS', 'scope': 'isolated Matrix transport only',
            'caller_recognized': 'b', 'recipient_recognized': 'a',
            'caller_received_pcm_bytes': final['received_audio_bytes'], 'recipient_received_pcm_bytes': peer_bytes,
            'completed': True, 'answered': True, 'same_request_id': True,
            'call_membership_cleared': True, 'physical_calls': 0,
            'rtc_power_policy_verified': True, 'unrelated_state_denied': True,
            'exact_pair_verified': True, **admission_fields(progress.admission)}), flush=True)
    finally:
        if call_id and not finished:
            try:
                await asyncio.to_thread(dispatcher.dispatch, 'userio.calls.matrix.stop', {'call_id': call_id}, principal=owner)  # same owned call only, no retry of start
            except Exception:
                pass
        stop.set()
        if not peer.done():
            peer.cancel()
        await asyncio.gather(peer, return_exceptions=True)
        server.close()
        await server.wait_closed()
        store.close()


def main(progress):
    require_namespace(os.environ.get('QA_NAMESPACE'))
    # No proxies or externally inherited settings. The pod has no production mounts.
    for name in list(os.environ):
        if name.lower().endswith('_proxy'):
            del os.environ[name]
    os.umask(0o077)
    progress.record('not_attempted')
    progress.enter('native_core_preflight')
    require_native_core(sys.executable, Path(__file__).with_name('check_installed_native_core.py'))
    progress.enter('service_readiness')
    wait_ready()
    progress.enter('register_a')
    a = register('a')
    progress.enter('register_b')
    b = register('b')
    progress.enter('create_room')
    room = request('POST', API + '/createRoom', a, {'visibility': 'private', 'preset': 'private_chat',
        'room_version': '10', 'invite': [USERS['b']], 'creation_content': {'m.federate': False},
        'initial_state': [{'type': 'm.room.guest_access', 'state_key': '',
                           'content': {'guest_access': 'forbidden'}}]}, phase='create_room')['room_id']
    require_room(room)
    progress.enter('join_room')
    request('POST', API + '/join/' + quote(room, safe=''), b, {}, phase='join_room')
    progress.enter('room_power_policy')
    configure_rtc_power(room, a, b)
    root = Path(tempfile.mkdtemp(prefix='qa-', dir='/qa'))
    os.environ.update(USERIO_CONNECTION_SECRETS_DIR=str(root / 'secrets'), USERIO_MATRIX_RTC_AUTH_URL=AUTH,
                      AGENTCALL_TTS_PHONE_FALLBACK='0')
    progress.enter('auth_server')
    auth = auth_server(room, json.loads(Path('/qa/livekit.json').read_text())['keys']['qa'])
    thread = threading.Thread(target=auth.serve_forever, daemon=True)
    thread.start()
    try:
        progress.enter('caller_setup')
        asyncio.run(scenario(root, room, a, b, progress))
    finally:
        auth.shutdown()
        auth.server_close()
        thread.join(timeout=3)


if __name__ == '__main__':
    progress = Progress()
    try:
        main(progress)
    except Exception as error:
        print(json.dumps(failure(error, progress.phase, progress.admission, progress.evidence)), flush=True)
        raise SystemExit(1) from None
