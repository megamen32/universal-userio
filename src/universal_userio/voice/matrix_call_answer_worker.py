"""Answer one incoming Matrix call on the voice host with the Secretary SDK.

This is the callee half of a Matrix call. The UserIO runtime detected the
incoming call and handed it over the existing control transport; here the voice
host answers as the called account, joins the call and lets the existing
Secretary brain answer it.

The person identity is never taken from the request: it is resolved from this
host's verified identity registry, exactly like every other Secretary call. An
unmapped caller is refused instead of falling back to the guest branch.

No dialing, no second caller, no incident context: the first mode is secretary
and the mode follows the existing SDK handoff contract.
"""
from __future__ import annotations

import asyncio
import json
import os
from pathlib import Path
import stat
import time
import urllib.parse
import urllib.request
import uuid
from typing import Any, Mapping
from universal_userio.matrix_dot_route import MatrixDotRoute
from universal_userio.matrix_voice_recipient import recipient_context

try:  # the voice host runs the bridge as a script, not as a package
    from .agentcall_realtime_bridge import (
        BackendConfig,
        EventBroker,
        LocalSpeechPipeline,
        OWNER_GREETING,
        PreparedCall,
        READY_SPEECH,
        UUID_KIND,
        handle_call,
        load_wait_prompts,
        pack_audiosocket_frame,
        text_for_speech,
    )
    from .agentcall_bridge.herder_dot import HerderDotBrain
    from .noticeplace_voice_context import trusted_owners
except ImportError:  # pragma: no cover - the flat runtime layout
    from agentcall_realtime_bridge import (
        BackendConfig,
        EventBroker,
        LocalSpeechPipeline,
        OWNER_GREETING,
        PreparedCall,
        READY_SPEECH,
        UUID_KIND,
        handle_call,
        load_wait_prompts,
        pack_audiosocket_frame,
        text_for_speech,
    )
    from agentcall_bridge.herder_dot import HerderDotBrain
    from noticeplace_voice_context import trusted_owners

MEMBER = "org.matrix.msc3401.call.member"
CALLEE_ACTION = "matrix_answer_transport"
OWNER_CALL_SECONDS = 7200  # as on the phone line
MEDIA_SETTLES, KEY_ARRIVES = 0.4, 1.8  # until a client that has just taken our track really plays it


def server_voice_config(config):
    """Matrix never needs a device: reuse the deployed server speech profile.

    The voice host may run the telephone profile, whose synthesis needs the
    physical phone. Matrix calls must never depend on that device, so the
    existing Matrix transport profile is applied before anything is spoken.
    """
    from universal_userio.matrix_call_worker import server_voice_config as existing_profile
    return existing_profile(config)


def _request(server: str, token: str, method: str, path: str, payload=None) -> Any:
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Authorization": "Bearer " + token}
    if body is not None:
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(server + path, data=body, headers=headers, method=method)
    with urllib.request.urlopen(request, timeout=20) as response:
        raw = response.read()
    return json.loads(raw) if raw else {}


def resolve_person(caller: str, identities: Mapping[str, str]) -> str:
    """Resolve the caller's person UUID in this host's verified registry."""
    person = identities.get("matrix:" + caller, "")
    if not person:
        raise PermissionError("matrix caller is not a registered person on this host")
    uuid.UUID(person)
    return person


def is_owner(person: str, identities: Mapping[str, str]) -> bool:
    """The owner is the person whose phone number this host knows. Other registered callers are guests."""
    return any(key.startswith("phone:") and value == person for key, value in identities.items())


def private_file(name: str, settings: Mapping[str, str]) -> str:
    """Read a bounded configuration file that only the service or root can open."""
    path = Path(settings[name])
    meta = path.stat()
    if meta.st_uid not in trusted_owners() or stat.S_IMODE(meta.st_mode) & 0o077:
        raise PermissionError("voice configuration must be private and service-owned")
    if meta.st_size > 16384:
        raise ValueError("voice configuration exceeds bound")
    return path.read_text().strip()


def load_identities(settings: Mapping[str, str] | None = None) -> Mapping[str, str]:
    """The verified identity map of this host.

    The path is the supervised secret of the voice host, resolved exactly as
    the bridge resolves it. The identity of a caller is never taken from the
    request.
    """
    import json as _json
    resolved = dict(settings or {})
    resolved["EXMANAGER_VOICE_IDENTITIES_FILE"] = (
        resolved.get("EXMANAGER_VOICE_IDENTITIES_FILE")
        or os.environ.get("EXMANAGER_VOICE_IDENTITIES_FILE")
        or "/etc/agentcall-secretary-identities.json")
    return _json.loads(private_file("EXMANAGER_VOICE_IDENTITIES_FILE", resolved))


class _ControlBroker:
    """Forward engine events and correlate announced text with local PCM ACKs.

    The full agent transcript consists of announced phrases, not proof they
    played. Only locally captured PCM after the matching event contributes to
    the transport receipt; Secretary completion comes from the separate ledger.
    """

    def __init__(self, inner: EventBroker, writer: asyncio.StreamWriter, *,
                 call_id: str | None = None, private_transcript: bool = False) -> None:
        self.inner = inner
        self.writer = writer
        self.call_id = call_id
        self.spoken: list[str] = []
        self.captured: list[str] = []
        self.pending_text = ""
        self.failed = False
        self.ended = False
        self.private_transcript = private_transcript

    async def accept(self, reader, writer) -> None:
        await self.inner.accept(reader, writer)

    async def emit(self, event: Mapping[str, Any]) -> None:
        payload = dict(event)
        if payload.get("event") == "transcript_final" and payload.get("speaker") == "agent":
            raw_text = payload.get("text")
            text = raw_text.strip() if isinstance(raw_text, str) else ""
            if text:
                self.spoken.append(text)
            self.pending_text = text if self.call_id and payload.get("callId") == self.call_id and not self.ended else ""
        if self.call_id and payload.get("callId") == self.call_id:
            if payload.get("event") == "error" and payload.get("recoverable") is not True:
                self.failed = True
            elif payload.get("event") == "ended":
                self.ended = True
                self.pending_text = ""
        if not (self.private_transcript and payload.get("event") == "transcript_final"):
            await self.inner.emit(payload)

    def acknowledge_pcm(self, pcm: bytes) -> None:
        # A successful local SDK capture after the announced phrase is
        # evidence of non-silent PCM, not proof of remote playback or a turn.
        if self.pending_text and pcm and len(pcm) % 2 == 0 and any(pcm):
            self.captured.append(self.pending_text)
            self.pending_text = ""

    @property
    def transcript(self) -> str:
        """The announced transcript of this call, in order."""
        return " ".join(self.spoken).strip()


async def feed_incoming_audio(reader, frames, *, transport_ready, stopped,
                              limit: int = 1024 * 1024) -> int:
    """Feed the caller's audio after the call id frame.

    The engine reads the call id as the first frame of the reader, so the
    incoming audio waits for it. LiveKit keeps the frames meanwhile; no frame
    can overtake the call id.
    """
    await transport_ready.wait()
    fed = 0
    async for frame in frames:
        if stopped.is_set():
            break
        if len(reader._buffer) + len(frame) + 3 > limit:
            raise BufferError("Matrix incoming audio exceeds bounded buffer")
        reader.feed_data(pack_audiosocket_frame(0x16, frame))
        fed += 1
    return fed


async def watch_call(room, caller: str, hang_up, control, *, every: float = 5, missing: int = 3) -> None:
    """End the call when the caller is gone, and tell the runtime now and then that it is still on.

    The runtime gives up on a control stream that is silent for four minutes.
    """
    gone = beat = 0
    while True:
        await asyncio.sleep(every)
        there = any(participant.identity.startswith(caller + ":") for participant in room.remote_participants.values())
        gone = 0 if there else gone + 1
        if gone >= missing:
            hang_up()
            return
        beat += 1
        if beat % 12 == 0 and control is not None:
            control.write(b'{"event": "alive"}\n')
            await control.drain()


class _RtcWriter:
    """The engine's audio sink: capture the local track for the SFU.

    The engine writes audio synchronously and awaits the drain, exactly like the
    AudioSocket writer it replaces; the drain is where the frames reach the
    LiveKit source.
    """

    def __init__(self, source, hung_up: asyncio.Event, rtc: Any = None, *,
                 broker: _ControlBroker | None = None) -> None:
        self.source = source
        self.broker = broker
        self.hung_up = hung_up
        self.rtc = rtc
        self.sample_rate = 48000
        self.paces_audio = True
        self.pending = bytearray()
        self.closed = False

    def write(self, data: bytes) -> None:
        self.pending.extend(data)

    async def drain(self) -> None:
        rtc = self.rtc
        if rtc is None:
            from livekit import rtc
        while len(self.pending) >= 3:
            length = int.from_bytes(self.pending[1:3], "big")
            if len(self.pending) < 3 + length:
                return
            kind = self.pending[0]
            pcm = bytes(self.pending[3:3 + length])
            del self.pending[:3 + length]
            if kind == 0x16:
                if self.hung_up.is_set() or self.closed:
                    continue
                try:
                    await self.source.capture_frame(rtc.AudioFrame(pcm, 48000, 1, len(pcm) // 2))
                except Exception:
                    if self.broker is not None:
                        self.broker.failed = True
                    raise
                if self.broker is not None:
                    self.broker.acknowledge_pcm(pcm)
            elif kind == 0x02:
                self.hung_up.set()

    def can_write_eof(self) -> bool:
        return True

    def is_closing(self) -> bool:
        return self.closed

    async def finish_audio(self, *, should_stop) -> None:
        from universal_userio.matrix_call_worker import finish_rtc_audio
        await finish_rtc_audio(self.source, should_stop)

    async def wait_closed(self) -> None:
        return None

    def close(self) -> None:
        self.closed = True

    def get_extra_info(self, name: str, default=None):
        return default

    async def emit(self, event: Mapping[str, Any]) -> None:
        return None


def transport_receipt(broker: "_ControlBroker", person: str, call_id: str, *,
                      cleanup_acknowledged: bool = False) -> dict[str, Any]:
    """A transport receipt of the answered call.

    The state of the Secretary turn is read from the application ledger of
    that call and turn. The local speech ACK requires non-silent captured PCM
    after an exact agent transcript, an exact ended event and no fatal error.
    This is not a claim of intelligible or remotely received audio.
    Cleanup ACK means the own-membership clear PUT returned an event id and
    local disconnect/close returned normally. It is not remote membership
    readback or application completion.
    """
    speech_ack = (broker.call_id == call_id and bool(broker.captured)
                  and broker.ended and not broker.failed)
    return {
        "type": "receipt",
        "state": "answered" if speech_ack else "unknown" if broker.spoken or broker.failed else "unanswered",
        "text": ("[текст сохранён в личной цепочке]" if broker.captured else "")
                if broker.private_transcript else " ".join(broker.captured),
        "person": person,
        "callId": call_id,
        "turns": len(broker.captured),
        "cleanup_acknowledged": cleanup_acknowledged,
        "local_speech_acknowledged": speech_ack,
    }


async def answer_incoming_call(request: Mapping[str, Any], config: BackendConfig, *,
                               broker: EventBroker, writer: asyncio.StreamWriter,
                               identities: Mapping[str, str] | None = None,
                               control_reader=None) -> dict[str, Any]:
    """Answer the admitted call, run the Secretary and return the terminal receipt."""
    from livekit import rtc

    # The speech profile is fixed before the greeting and the conversation:
    # a Matrix call never waits for the telephone device.
    config = server_voice_config(config)

    call = dict(request.get("call") or {})
    account = dict(request.get("account") or {})
    identity = dict(request.get("identity") or {})
    rtc_auth_url = str(request.get("rtc_auth_url") or "").rstrip("/")
    room_id = str(call.get("room_id") or "")
    caller = str(call.get("caller") or "")
    if not room_id or not caller or not account.get("access_token") or not rtc_auth_url \
            or not account.get("homeserver"):
        raise ValueError("incomplete Matrix answer request")
    settings = identities if identities is not None else load_identities(dict(config.__dict__) if hasattr(config, "__dict__") else {})
    person = resolve_person(caller, settings)

    server = str(account.get("homeserver") or "")
    token = str(account["access_token"])
    own_user_id = str(account.get("matrix_user_id") or "")
    account_ref = str(account.get("id") or "")
    route = MatrixDotRoute.from_env(os.environ)
    dot_contact = route is not None and route.selects(account_ref, own_user_id)
    if dot_contact and not route.permits(account_ref, own_user_id, caller):
        raise PermissionError("Matrix Dot caller or account not authorized")
    engine_call_id = str(uuid.UUID(str(call.get("engine_call_id") or uuid.uuid4())))
    brain = None
    if dot_contact:
        brain = HerderDotBrain(
            target=os.environ.get("AGENTCALL_MATRIX_DOT_TARGET", ""),
            url=os.environ.get("AGENTCALL_MATRIX_DOT_MCP_URL", ""),
            token=private_file("AGENTCALL_MATRIX_DOT_TOKEN_FILE", os.environ),
            call_ref=engine_call_id,
        )
        who = await asyncio.to_thread(_request, server, token, "GET", "/_matrix/client/v3/account/whoami")
        if not isinstance(who, Mapping) or who.get("user_id") != own_user_id:
            raise PermissionError("Matrix Dot token is not bound to the called account")
    device = str(identity.get("device_id") or "")
    if not device:
        devices = await asyncio.to_thread(_request, server, token, "GET", "/_matrix/client/v3/devices")
        device = str((devices.get("devices") or [{}])[0].get("device_id") or "")
        if not device:
            raise ValueError("Matrix answer device is unknown")

    room_path = "/_matrix/client/v3/rooms/" + urllib.parse.quote(room_id, safe="")
    state = await asyncio.to_thread(_request, server, token, "GET", room_path + "/state")
    joined = {str(event.get("state_key")) for event in state
              if event.get("type") == "m.room.member"
              and (event.get("content") or {}).get("membership") == "join"}
    if not own_user_id or own_user_id == caller or joined != {own_user_id, caller}:
        raise PermissionError("Matrix call room is not the exact caller-callee pair")
    # Match the outgoing transport: joining without authenticated MatrixRTC
    # media keys would publish clear media into an encrypted room. Keep this
    # closed until the account's Matrix crypto session can supply those keys.
    crypto = None
    if any(event.get("type") == "m.room.encryption" for event in state):
        from universal_userio.matrix_rtc_crypto import MediaEncryption
        crypto = MediaEncryption(request, control_reader, writer)
        device = await crypto.prepare()
    focus = dict(call.get("focus") or {})
    if not focus.get("livekit_service_url"):
        raise ValueError("Matrix call has no LiveKit focus")

    state_key = "_" + own_user_id + "_" + device + "_m.call"
    content = {
        # The published membership keeps the room-scoped call id of the working
        # caller; the internal engine uuid never reaches the wire.
        "application": "m.call", "call_id": "", "device_id": device,
        "expires": int(call.get("expires_ms") or 240000),
        "foci_preferred": [focus], "focus_active": {"focus_selection": "oldest_membership", "type": "livekit"},
        "m.call.intent": "audio", "membershipID": str(uuid.uuid4()), "scope": "m.room",
    }
    membership_path = room_path + "/state/" + MEMBER + "/" + urllib.parse.quote(state_key, safe="")
    openid = await asyncio.to_thread(_request, server, token, "POST",
                                     "/_matrix/client/v3/user/" + urllib.parse.quote(own_user_id, safe="") + "/openid/request_token", {})
    sfu = await asyncio.to_thread(_request, rtc_auth_url, "", "POST", "/sfu/get",
                    {"room": room_id, "openid_token": openid, "device_id": device})
    room = rtc.Room()
    source = rtc.AudioSource(48000, 1, queue_size_ms=200)
    audio_reader = asyncio.StreamReader(limit=1024 * 1024)
    stopped = asyncio.Event()
    transport_ready = asyncio.Event()
    media_tasks: set[asyncio.Task] = set()

    def hang_up(*_) -> None:
        if not stopped.is_set():
            stopped.set()
            audio_reader.feed_eof()

    published = False
    membership_clear_ack = False
    disconnected = False
    source_closed = False

    async def capture(track, publication=None, participant=None) -> None:
        try:
            if crypto and (publication.encryption_type != rtc.EncryptionType.GCM or
                           not await crypto.authorize(room, participant.identity)):
                control_broker.failed = True
                hang_up()
                return
            stream = rtc.AudioStream(track, sample_rate=48000, num_channels=1, frame_size_ms=20, capacity=100)

            async def frames():
                async for event in stream:
                    yield bytes(event.frame.data)

            await feed_incoming_audio(audio_reader, frames(),
                                       transport_ready=transport_ready, stopped=stopped)
        except Exception as error:
            control_broker.failed = True
            if crypto:
                crypto.failure = type(error).__name__
            hang_up()

    @room.on("track_subscribed")
    def subscribed(track, publication, participant) -> None:
        if participant.identity.startswith(caller + ":"):
            task = asyncio.create_task(capture(track, publication, participant))
            media_tasks.add(task)
            task.add_done_callback(media_tasks.discard)

    @room.on("participant_disconnected")
    def left(participant) -> None:
        if participant.identity.startswith(caller + ":"):
            hang_up()

    room.on("disconnected")(hang_up)

    # The engine expects the call id as the first audio frame.
    control_broker = _ControlBroker(broker, writer, call_id=engine_call_id,
                                    private_transcript=brain is not None)
    max_seconds = int(call.get("max_seconds") or 120)
    if not 30 <= max_seconds <= 600:
        max_seconds = 120
    owner = is_owner(person, settings)
    if owner:
        max_seconds = OWNER_CALL_SECONDS
    try:
        # The whole setup belongs to the cleanup: a failure after the
        # membership is published must not leave a stale call member, a
        # connected room or a running capture behind.
        await room.connect(sfu["url"], sfu["jwt"], crypto.options(rtc) if crypto else rtc.RoomOptions(connect_timeout=15))
        # The membership is published only after the media is ready, so a failed
        # setup never leaves a stale call member behind.
        await asyncio.to_thread(_request, server, token, "PUT", membership_path, content)
        published = True
        if crypto:
            await crypto.start(room, hang_up)
        publication = await room.local_participant.publish_track(
            rtc.LocalAudioTrack.create_audio_track("UserIO Secretary", source),
            rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_MICROPHONE),
        )

        if crypto:
            await crypto.wait_ready()
        try:  # words spoken before the caller's client takes the track are lost to him
            await asyncio.wait_for(publication.wait_for_subscription(), 5)
        except asyncio.TimeoutError:
            pass
        await asyncio.sleep(MEDIA_SETTLES if crypto is None else KEY_ARRIVES)
        greeting = ("Привет! Это Гоша. Слушаю." if brain is not None else
                    OWNER_GREETING if owner else "Здравствуйте. Я голосовой секретарь. Слушаю вас.")
        greeting_pcm = READY_SPEECH.get(text_for_speech(greeting)) or await asyncio.to_thread(
            LocalSpeechPipeline(config).synthesize, greeting)
        try:
            from .agentcall_dot import matrix_dot
        except ImportError:  # pragma: no cover - the flat runtime layout
            from agentcall_dot import matrix_dot
        prepared = PreparedCall(
            greeting, greeting_pcm, "", bytes(320),
            "Владелец звонит личному помощнику через Matrix. Выясни его задачу, не предполагай цель звонка." if owner else "",
            {"call_mode": "incoming" if owner else "incoming_guest", "voice_transport": "matrix", "voice_target": caller,
             **recipient_context(call, caller=caller, account_ref=str(account.get("id") or ""), room_id=room_id)},
            time.time(), load_wait_prompts(),
            account_ref=str(account.get("id") or ""), peer_ref=room_id, peer_label=caller,
            host_answered_incoming=True,
            matrix_inbound_transport=True,
            dot=matrix_dot(caller, own_user_id) if brain is None else None,
            brain=brain,
        )
        media_tasks.add(asyncio.create_task(watch_call(room, caller, hang_up, writer)))
        audio_reader.feed_data(pack_audiosocket_frame(UUID_KIND, uuid.UUID(engine_call_id).bytes))
        # The call id is the first frame of the reader; only now may the incoming
        # audio follow it.
        transport_ready.set()
        await asyncio.wait_for(
            handle_call(
                audio_reader, _RtcWriter(source, stopped, broker=control_broker), control_broker, config,
                {engine_call_id: prepared},
            ),
            timeout=max_seconds + 120)
    finally:
        stopped.set()
        if crypto:
            await crypto.close()
        for task in list(media_tasks):
            task.cancel()
        await asyncio.gather(*media_tasks, return_exceptions=True)
        if published:
            # The call member of this participant never outlives the call.
            try:
                clear = await asyncio.to_thread(_request, server, token, "PUT", membership_path, {})
                event_id = clear.get("event_id") if isinstance(clear, Mapping) else None
                membership_clear_ack = isinstance(event_id, str) and bool(event_id.strip())
            except Exception:
                pass
        try:
            await room.disconnect()
            disconnected = True
        except Exception:
            pass
        try:
            await source.aclose()
            source_closed = True
        except Exception:
            pass
    if crypto and crypto.failure:
        raise RuntimeError("Matrix media key lifecycle failed")
    if brain is not None and not brain.cleanup_acknowledged:
        control_broker.failed = True
    return transport_receipt(
        control_broker, person, engine_call_id,
        cleanup_acknowledged=(membership_clear_ack and disconnected and source_closed
                              and (brain is None or brain.cleanup_acknowledged)),
    )
