"""Owner question calls through the one AgentCall phone gateway, on the wire.

The real ``CallController`` control socket and AudioSocket listener run here;
only Asterisk is fake. It receives the exact ``channel originate`` command,
connects back over TCP with AudioSocket frames (UUID, audio, DTMF, hangup)
and records the prompt audio it hears. Synthetic only: no number, no call.
"""
import asyncio
import json
import os
import re
import socket
import struct
import threading
import time
import uuid

import pytest

import agentcall_realtime_bridge as bridge
import agentcall_question_call as gateway_side
from universal_userio.question_call_core import Config, PROTOCOL
from universal_userio.question_phone_gateway import GatewayAdapter, drain_at_start
from universal_userio.question_phone_route import QuestionCallRoute

CONFIG = Config(enabled=True, account_ref='phone:fixture-gateway', target_ref='agentcall.configured_owner',
                actor='fixture-owner', store_generation='gen-1')
TONE = {'да': 900, 'подтверждаю': 1800, 'нет': 2700}


def frame(kind, payload=b''):
    return bytes((kind,)) + struct.pack('!H', len(payload)) + payload


def voice(word, seconds=0.3):
    return struct.pack('<h', TONE[word]) * int(8000 * seconds)


def fake_transcribe(pcm):
    loudest = max(abs(v) for v in struct.unpack(f'<{len(pcm) // 2}h', pcm)) if pcm else 0
    return next((w for w, level in TONE.items() if abs(level - loudest) < 200), '')


class FakeAsterisk:
    """Speaks AudioSocket to the gateway exactly as Asterisk's AudioSocket() app."""

    def __init__(self, script=(), answer=True):
        self.script, self.answer = list(script), answer
        self.commands, self.prompts = [], []
        self.loop = None

    async def originate(self, argv):
        self.commands.append(list(argv))
        match = re.search(r'AudioSocket ([0-9a-f-]{36}),127\.0\.0\.1:(\d+)$', argv[-1])
        assert argv[:2] == ['/usr/sbin/asterisk', '-rx'] and match, argv
        if self.answer:
            asyncio.get_running_loop().create_task(self.channel(match[1], int(match[2])))

    async def hear_prompt(self, reader):
        """One prompt = audio frames followed by a pause."""
        got = b''
        while True:
            try:
                header = await asyncio.wait_for(reader.readexactly(3), 0.25 if got else 5)
            except asyncio.TimeoutError:
                self.prompts.append(len(got))
                return True
            except (asyncio.IncompleteReadError, ConnectionError):
                header = b'\0\0\0'
            body = await reader.readexactly(struct.unpack('!H', header[1:])[0])
            if header[0] == 0x00:
                if got:
                    self.prompts.append(len(got))
                return False
            got += body

    async def channel(self, call_id, port):
        reader, writer = await asyncio.open_connection('127.0.0.1', port)
        writer.write(frame(0x01, uuid.UUID(call_id).bytes))
        for action, value in self.script:
            if not await self.hear_prompt(reader):
                break
            if action == 'dtmf':
                writer.write(frame(0x03, value.encode()))
            elif action == 'say':
                pcm = voice(value) + b'\0\0' * 8000
                for start in range(0, len(pcm), 320):
                    writer.write(frame(0x10, pcm[start:start + 320]))
            elif action == 'hangup':
                writer.write(frame(0x00))
                await writer.drain()
                break
            await writer.drain()
        else:
            await self.hear_prompt(reader)  # the goodbye
        try:
            while await reader.read(4096):
                pass
        except ConnectionError:
            pass
        writer.close()


class Gateway:
    """The real CallController sockets in one background event loop."""

    def __init__(self, tmp_path, asterisk, *, clock=time.time, enabled=True, line=True, ring=2.0,
                 drop_on_listen=False):
        self.asterisk, self.control = asterisk, str(tmp_path / 'control.sock')
        self.loop = asyncio.new_event_loop()
        self.controller = bridge.CallController(bridge.BackendConfig.from_environment(), {},
                                                event_broker=bridge.EventBroker(tmp_path / 'events.sock'))

        async def synthesize(text):
            return struct.pack('<h', 500) * 800  # 0.1 s at 8 kHz

        settings = gateway_side.Settings(enabled=enabled, target_ref=CONFIG.target_ref, target='+10000000000',
                                         ring_seconds=ring, listen_seconds=3, frame_seconds=0.002,
                                         end_silence=0.3)
        deps = gateway_side.Deps(originate=asterisk.originate, synthesize=synthesize,
                                 transcribe=fake_transcribe, line_ready=lambda: line, clock=clock)
        calls = gateway_side.QuestionCalls(settings, deps, audio_port_of=lambda: self.port)
        if drop_on_listen:  # the control connection dies while the call is up
            converse = calls.converse

            async def dropping(control_reader, control, audio_reader, audio):
                listen = calls.listen

                async def lost(inbox, hung):
                    control.transport.abort()
                    return await listen(inbox, hung)
                calls.listen = lost
                await converse(control_reader, control, audio_reader, audio)
            calls.converse = dropping
        self.controller._question_calls_instance = calls
        started = threading.Event()

        async def run():
            self.unix = await asyncio.start_unix_server(self.controller.accept, path=self.control)
            self.tcp = await asyncio.start_server(self.controller.accept_audio, '127.0.0.1', 0)
            self.port = self.tcp.sockets[0].getsockname()[1]
            self.controller.audio_port = self.port
            started.set()

        threading.Thread(target=self.loop.run_forever, daemon=True).start()
        asyncio.run_coroutine_threadsafe(run(), self.loop)
        assert started.wait(5)

    def close(self):
        async def stop():
            tasks = [t for t in asyncio.all_tasks() if t is not asyncio.current_task()]
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
        asyncio.run_coroutine_threadsafe(stop(), self.loop).result(5)
        self.loop.call_soon_threadsafe(self.loop.stop)


@pytest.fixture
def gateway(tmp_path):
    made = []

    def make(asterisk, **options):
        made.append(Gateway(tmp_path, asterisk, **options))
        return made[-1]
    yield make
    for item in made:
        item.close()


def admission(attempt='att-1', not_after=None):
    return {'protocol': PROTOCOL, 'request_id': 'req-' + attempt, 'attempt_id': attempt,
            'not_after': not_after or time.time() + 600, 'question': 'Deploy the fix now?',
            'choices': [{'value': 'yes', 'label': 'да'}, {'value': 'no', 'label': 'нет'}],
            'store_generation': CONFIG.store_generation,
            'expected_binding': {'actor_id': CONFIG.actor, 'account_ref': CONFIG.account_ref,
                                 'target_ref': CONFIG.target_ref}}


def route_for(tmp_path, gw, **adapter_options):
    adapter = GatewayAdapter(gw.control, **adapter_options)
    return QuestionCallRoute(tmp_path / 'calls.sqlite3', adapter, CONFIG)


def ask(route, attempt='att-1', **options):
    route.admit(admission(attempt, **options))
    return route.dial(attempt)


def test_dtmf_answer_is_confirmed_after_one_originate_with_the_deadline(tmp_path, gateway):
    asterisk = FakeAsterisk([('dtmf', '1'), ('dtmf', '1')])
    gw = gateway(asterisk)
    view = ask(route_for(tmp_path, gw))
    assert view['state'] == 'confirmed', view
    assert view['receipt']['value'] == 'yes' and view['receipt']['input_method'] == 'dtmf'
    assert len(asterisk.commands) == 1
    assert asterisk.commands[0][2].startswith('channel originate Local/+10000000000@gateway-outbound ')
    deadline = time.time() + 3
    while len(asterisk.prompts) < 3 and time.time() < deadline:
        time.sleep(0.02)
    assert len(asterisk.prompts) == 3 and all(asterisk.prompts)  # question, readback, goodbye


def test_speech_answer_is_confirmed_through_the_recogniser(tmp_path, gateway):
    asterisk = FakeAsterisk([('say', 'да'), ('say', 'подтверждаю')])
    view = ask(route_for(tmp_path, gateway(asterisk)))
    assert view['state'] == 'confirmed', view
    assert view['receipt']['value'] == 'yes' and view['receipt']['input_method'] == 'speech'


def test_hang_up_before_the_confirmation_is_no_answer(tmp_path, gateway):
    asterisk = FakeAsterisk([('dtmf', '1'), ('hangup', '')])
    view = ask(route_for(tmp_path, gateway(asterisk)))
    assert view['state'] == 'no_answer', view
    assert 'value' not in view['receipt']


def test_nobody_picks_up_is_no_answer(tmp_path, gateway):
    asterisk = FakeAsterisk(answer=False)
    view = ask(route_for(tmp_path, gateway(asterisk, ring=0.5)))
    assert view['state'] == 'no_answer', view
    assert len(asterisk.commands) == 1


def test_lost_gateway_connection_is_unknown_and_never_dialled_again(tmp_path, gateway):
    asterisk = FakeAsterisk([('dtmf', '1'), ('dtmf', '1')])
    route = route_for(tmp_path, gateway(asterisk, drop_on_listen=True))
    view = ask(route)
    assert view['state'] == 'unknown', view
    route.drain()
    assert route.dial('att-1')['state'] == 'unknown'
    assert len(asterisk.commands) == 1


def test_gateway_itself_refuses_a_late_originate(tmp_path, gateway):
    asterisk = FakeAsterisk([('dtmf', '1'), ('dtmf', '1')])
    gw = gateway(asterisk, clock=lambda: time.time() + 3600)  # the gateway's clock is past not_after
    adapter = GatewayAdapter(gw.control)
    spec = {'call_id': str(uuid.uuid4()), 'request_id': 'r', 'attempt_id': 'a', 'account_ref': CONFIG.account_ref,
            'target_ref': CONFIG.target_ref, 'not_after': time.time() + 600}
    assert adapter.originate(spec) == {'outcome': 'refused'}
    view = ask(route_for(tmp_path, gw))
    assert view['state'] == 'refused', view
    assert asterisk.commands == []


def test_unknown_target_ref_is_refused_without_a_dial(tmp_path, gateway):
    asterisk = FakeAsterisk()
    adapter = GatewayAdapter(gateway(asterisk).control)
    spec = {'call_id': str(uuid.uuid4()), 'target_ref': 'someone.else', 'not_after': time.time() + 600}
    assert adapter.originate(spec) == {'outcome': 'refused'}
    assert asterisk.commands == []


def test_readiness_is_ready_only_with_a_capable_gateway(tmp_path, gateway):
    ready = route_for(tmp_path, gateway(FakeAsterisk())).readiness()
    assert ready['ready'] is True and ready['confirmed_answer'] is True
    assert QuestionCallRoute(tmp_path / 'b.sqlite3', None, CONFIG).readiness()['ready'] is False
    missing = QuestionCallRoute(tmp_path / 'c.sqlite3', GatewayAdapter(str(tmp_path / 'none.sock')), CONFIG)
    assert missing.readiness()['ready'] is False
    off = tmp_path / 'off'
    off.mkdir()
    assert route_for(off, gateway(FakeAsterisk(), enabled=False)).readiness()['ready'] is False
    down = tmp_path / 'down'
    down.mkdir()
    assert route_for(down, gateway(FakeAsterisk(), line=False)).readiness()['ready'] is False


def test_start_drains_waiting_attempts_once_and_leaves_a_found_dialling_unknown(tmp_path, gateway):
    asterisk = FakeAsterisk([('dtmf', '1'), ('dtmf', '1')])
    gw = gateway(asterisk)
    before = QuestionCallRoute(tmp_path / 'calls.sqlite3', GatewayAdapter(gw.control), CONFIG)
    before.admit(admission('waiting'))
    before.admit(admission('crashed'))
    assert before.store.claim('crashed', 'dead-process', time.time(), CONFIG.store_generation)
    after = route_for(tmp_path, gw)
    drain_at_start(after)
    assert after.readback('waiting')['state'] == 'confirmed'
    assert after.readback('crashed')['state'] == 'unknown'
    assert len(asterisk.commands) == 1


def test_production_wiring_is_off_by_default():
    class Service:
        pass
    service = Service()
    from universal_userio.question_phone_gateway import install
    assert install(service, {}) is None
    assert getattr(service, '_question_phone_adapter', None) is None
    assert gateway_side.settings_from_env({}).enabled is False


def test_gateway_builds_its_own_question_calls_and_reports_disabled(tmp_path, monkeypatch):
    monkeypatch.delenv('AGENTCALL_QUESTION_CALLS', raising=False)
    controller = bridge.CallController(bridge.BackendConfig.from_environment(), {},
                                       event_broker=bridge.EventBroker(tmp_path / 'events.sock'))
    monkeypatch.setattr(controller, '_s21_registered', lambda: True)
    probe = asyncio.run(controller._question_calls().probe())
    assert probe['question_call'] is False and probe['reason'] == 'disabled'
    assert controller._question_calls() is controller._question_calls()
