"""Fast unit: call admission, no replay, answer identity (expected 1s, max 10s)."""
import json
import uuid
from unittest.mock import Mock

import pytest
from universal_userio import matrix_calls, call_audio


@pytest.fixture(autouse=True)
def isolated_control_config(tmp_path,monkeypatch):
    monkeypatch.setattr(matrix_calls,'CONTROL_CONFIG',tmp_path/'matrix-control.json')
from universal_userio.matrix_calls import MEMBER, MatrixCalls, fresh_answer


def test_late_barge_in_clears_the_rtc_tail_while_playout_is_waiting():
    # Fast unit expected<1s/max10s; detects interruption after final drain.
    import asyncio
    from universal_userio.matrix_call_worker import finish_rtc_audio
    async def check():
        started=asyncio.Event();released=asyncio.Event();stopped=asyncio.Event()
        class Source:
            cleared=0
            async def wait_for_playout(self):
                started.set();await released.wait()
            def clear_queue(self):
                self.cleared+=1;released.set()
        source=Source();task=asyncio.create_task(finish_rtc_audio(source,stopped.is_set))
        await started.wait();assert not task.done()
        stopped.set();await asyncio.wait_for(task,1)
        assert source.cleared==1
    asyncio.run(check())


def test_noticeplace_call_stops_escalation_once_the_user_answers(monkeypatch):
    call_id=str(uuid.uuid4())
    record={'call_id':call_id,'target':'@owner:hs','channel':'matrix','status':'active',
        'answered':True,'acknowledged':False}
    class Calls:
        active={call_id:object()}
        lookups=0
        def get(self,_call_id,_user_id):
            self.lookups+=1
            if self.lookups==1: raise KeyError('call not found')
            return dict(record)
        def start(self,**_): return dict(record)
    calls=Calls()
    monkeypatch.setattr(matrix_calls,'calls_for',lambda _service:calls)
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ACCOUNT','matrix:owner')
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ROOM','!room:hs')
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_TARGET','@owner:hs')
    result=matrix_calls.noticeplace_call(None,'owner',{'incident_id':'incident-test',
        'title':'Проверка','body':'Состояние сервиса'})
    assert calls.lookups==1
    assert result['answered'] is True
    assert result['acknowledged'] is False
    assert result['ended'] is False
    assert result['safe_to_fallback'] is False


def test_rtc_tail_accepts_the_previous_gateway_during_rolling_deployment():
    import asyncio
    from universal_userio.matrix_call_worker import finish_rtc_audio
    async def check():
        released=asyncio.Event()
        class Source:
            cleared=0
            async def wait_for_playout(self):await released.wait()
            def clear_queue(self):self.cleared+=1;released.set()
        source=Source()
        await asyncio.wait_for(finish_rtc_audio(source,interrupted=True),1)
        assert source.cleared==1
        await finish_rtc_audio(source,interrupted=False)
        assert source.cleared==1
    asyncio.run(check())


def test_matrix_binds_frozen_voice_preparation_without_mutating_phone_peer():
    from dataclasses import dataclass
    from universal_userio.matrix_call_worker import bind_prepared
    @dataclass(frozen=True)
    class Prepared:
        account_ref: str = 'phone'
        peer_ref: str = '+example'
        peer_label: str = 'Owner'
        greeting_pcm: bytes = b'voice'
    original = Prepared()
    bound = bind_prepared(original, {'history_account_ref':'matrix:owner',
        'room_id':'!room:hs','target':'@recipient:hs'})
    assert (bound.account_ref,bound.peer_ref,bound.peer_label)==('matrix:owner','!room:hs','@recipient:hs')
    assert bound.greeting_pcm is original.greeting_pcm
    assert original.account_ref == 'phone'


def test_matrix_server_speech_keeps_dialogue_settings_without_phone(monkeypatch):
    from dataclasses import dataclass
    from universal_userio.matrix_call_worker import server_voice_config
    @dataclass(frozen=True)
    class Config:
        tts_provider: str = 'android-phone'
        tts_engine: str = 'android'
        tts_url: str = 'phone'
        speech_speed: float = 1.35
        model: str = 'existing'
    monkeypatch.setenv('AGENTCALL_TTS_SILERO_URL','http://server/synthesize')
    original=Config();bound=server_voice_config(original)
    assert (bound.tts_provider,bound.tts_url)==('qwen-warm','http://server/synthesize')
    assert (bound.speech_speed,bound.model)==(original.speech_speed,original.model)
    assert original.tts_provider=='android-phone'


def test_only_fresh_target_membership_is_an_answer():
    event = {'type':MEMBER,'sender':'@b:hs','event_id':'$new','origin_server_ts':101,
             'content':{'application':'m.call','expires':1000,
                        'foci_preferred':[{'type':'livekit','livekit_service_url':'https://rtc'}]}}
    assert fresh_answer([event],'@b:hs',100,{'$old'},'https://rtc')
    for change in ({'sender':'@other:hs'},{'origin_server_ts':99},{'event_id':'$old'},
                   {'content':{}},{'content':dict(event['content'],expires=0)}):
        assert not fresh_answer([dict(event,**change)],'@b:hs',100,{'$old'},'https://rtc')
    assert not fresh_answer([event],'@b:hs',100,set(),'https://different')


def test_restart_never_replays_an_admitted_call(tmp_path, monkeypatch):
    service=Mock();service._store.capability_enabled.return_value=True
    service._store.default_user_id='owner'
    service._store.accounts.return_value=[{'id':'matrix:caller','provider':'matrix',
        'enabled':True,'display_name':'@a:hs','credential_ref':'connector:test'}]
    monkeypatch.setattr(matrix_calls.ConnectorSecrets,'load',lambda *a,**k:
        {'homeserver':'https://hs','access_token':'private','matrix_user_id':'@a:hs'})
    monkeypatch.setattr(matrix_calls,'request_json',lambda *a,**k:{'user_id':'@a:hs'})
    monkeypatch.setattr(matrix_calls.threading.Thread,'start',lambda self:None)
    args=dict(user_id='owner',account_ref='matrix:caller',room_id='!r:hs',target='@b:hs',
              purpose='Проверить голос',request_id='once-unique-request',confirm=True)
    first=MatrixCalls(service,tmp_path).start(**args)
    after_restart=MatrixCalls(service,tmp_path)
    assert after_restart.start(**args)==dict(first,status='unknown')
    assert not after_restart.active
    with pytest.raises(ValueError,match='conflict'):after_restart.start(**dict(args,purpose='Другой звонок'))
    with pytest.raises(KeyError):after_restart.get(first['call_id'],'another-user')
    with pytest.raises(ValueError,match='confirmation'):after_restart.start(**dict(args,confirm=False))


def test_non_owner_uses_its_owned_matrix_account_and_model_alias(tmp_path, monkeypatch):
    service=Mock();service._store.default_user_id='owner'
    service._store.capability_enabled.return_value=True
    service._store.accounts.return_value=[{'id':'matrix:other','provider':'matrix','enabled':True,
        'display_name':'@other:hs','credential_ref':'connector:other'}]
    sentinel='sentinel-token-only-in-ephemeral-request'
    service._store.ai_settings.return_value={'endpoint':'https://api','model':'omniroute/minimax-combo-m3.1','token':sentinel}
    monkeypatch.setattr(matrix_calls.ConnectorSecrets,'load',lambda *a,**k:
        {'homeserver':'https://hs','access_token':'private','matrix_user_id':'@other:hs'})
    monkeypatch.setattr(matrix_calls,'request_json',lambda *a,**k:{'user_id':'@other:hs'})
    created=[]
    monkeypatch.setattr(matrix_calls.threading.Thread,'start',lambda self:created.append(self))
    record=MatrixCalls(service,tmp_path).start(user_id='other',account_ref='matrix:other',room_id='!r:hs',
        target='@b:hs',purpose='Проверить голос',request_id='other-unique-request',confirm=True)
    assert record['user_id']=='other'
    assert record['agent_context']['call_mode']=='incoming_guest'
    from types import SimpleNamespace
    from universal_userio.voice.agentcall_realtime_bridge import FastAgentIncidentBrain
    guest_brain=object.__new__(FastAgentIncidentBrain)
    guest_brain.config=SimpleNamespace(fast_agent_enabled=True, fast_agent_bin='/bin/true',
        fast_agent_python='/bin/true', fast_agent_mcp_script='/bin/true', llm_api_key='test-key')
    guest_brain.agent_context=record['agent_context']
    assert guest_brain.available is False
    assert record['voice_model']=='omniroute/minimax-combo-m3.1'
    durable=json.loads((tmp_path/record['call_id']/'call.json').read_text())
    assert durable['agent_context']['call_mode']=='incoming_guest'
    assert sentinel not in json.dumps(record)
    assert sentinel not in json.dumps(durable)
    assert len(created)==1 and created[0]._args[-1]['token']==sentinel


def test_non_owner_cannot_inject_owner_secretary_or_agent_session_context(tmp_path):
    service=Mock();service._store.default_user_id='owner'
    service._store.capability_enabled.return_value=True
    calls=MatrixCalls(service,tmp_path)
    with pytest.raises(PermissionError,match='server-controlled'):
        calls.start(user_id='other',account_ref='matrix:other',room_id='!r:hs',target='@b:hs',
            purpose='Test',request_id='non-owner-injected-context',confirm=True,
            agent_context={'call_mode':'incoming','session_id':'owner-private-session'})
    assert service._store.accounts.call_count == 0


def test_owner_matrix_call_uses_existing_secretary_context(tmp_path, monkeypatch):
    service=Mock();service._store.default_user_id='owner'
    service._store.capability_enabled.return_value=True
    service._store.accounts.return_value=[{'id':'matrix:owner','provider':'matrix','enabled':True,
        'display_name':'@bezrabotnyi:chat.bezrabotnyi.com','credential_ref':'connector:owner'}]
    monkeypatch.setattr(matrix_calls.ConnectorSecrets,'load',lambda *a,**k:
        {'homeserver':'https://hs','access_token':'private','matrix_user_id':'@bezrabotnyi:chat.bezrabotnyi.com'})
    monkeypatch.setattr(matrix_calls,'request_json',lambda *a,**k:{'user_id':'@bezrabotnyi:chat.bezrabotnyi.com'})
    monkeypatch.setattr(matrix_calls.threading.Thread,'start',lambda self:None)
    record=MatrixCalls(service,tmp_path).start(user_id='owner',account_ref='matrix:owner',room_id='!r:hs',
        target='@lhc_voice_tester_b_20261021:chat.bezrabotnyi.com',purpose='Секретарский QA',
        request_id='owner-secretary-unique-call',confirm=True)
    assert record['agent_context']=={'call_mode':'incoming'}
    durable=json.loads((tmp_path/record['call_id']/'call.json').read_text())
    assert durable['agent_context']=={'call_mode':'incoming'}
    from types import SimpleNamespace
    from universal_userio.voice.agentcall_realtime_bridge import FastAgentIncidentBrain
    brain=object.__new__(FastAgentIncidentBrain)
    brain.config=SimpleNamespace(fast_agent_enabled=True,fast_agent_bin='/bin/true',
        fast_agent_python='/bin/true',fast_agent_mcp_script='/bin/true',llm_api_key='test-key')
    brain.agent_context=record['agent_context']
    assert brain.available is True


def test_matrix_start_schema_does_not_expose_agent_context():
    from universal_userio.mcp_catalog import MATRIX_CALL_SPECS
    spec=next(item for item in MATRIX_CALL_SPECS if item.name=='userio.calls.matrix.start')
    assert 'agent_context' not in spec.input_schema['properties']


def test_explicit_stop_after_answer_is_recorded_but_not_a_terminal_receipt(tmp_path):
    call_id=str(uuid.uuid4());folder=tmp_path/call_id;folder.mkdir()
    record={'call_id':call_id,'user_id':'owner','status':'active','answered':True}
    (folder/'call.json').write_text(json.dumps(record))
    calls=MatrixCalls(Mock(),tmp_path)
    stopped=matrix_calls.threading.Event();calls.active[call_id]=stopped
    result=calls.stop(call_id,'owner')
    assert stopped.is_set()
    assert result['stop_requested'] is True
    assert json.loads((folder/'call.json').read_text())['stop_requested'] is True
    matrix_calls.settle_disconnected_call(result)
    assert result['status']=='unknown'


def test_voice_config_for_record_applies_only_model_alias():
    from dataclasses import dataclass
    from universal_userio.matrix_call_worker import voice_config_for_record
    @dataclass(frozen=True)
    class Config:
        fast_agent_model: str='server-default'
    config=Config()
    assert voice_config_for_record(config, {'voice_model':'omniroute/minimax-combo-m3.1'}).fast_agent_model == 'omniroute/minimax-combo-m3.1'
    assert voice_config_for_record(config, {}).fast_agent_model == 'server-default'


def test_voice_config_for_request_applies_endpoint_model_and_key_without_persisting_secret(monkeypatch):
    from dataclasses import dataclass
    from universal_userio.matrix_call_worker import voice_config_for_request
    @dataclass(frozen=True)
    class Config:
        fast_agent_model: str='server-default'; fast_agent_base_url: str='server-url'
        llm_url: str='llm-url'; llm_api_key: str='server-key'; llm_model: str='server-model'
        llm_provider: str='ollama'; llm_max_completion_tokens: int=256; llm_reasoning_effort: str='low'
        request_timeout: int=10
        system_prompt: str='Тестовый звонок'
        tts_provider: str='qwen-warm'; tts_url: str='http://tts.server'
        fast_agent_fallback_enabled: bool=True
    config=Config()
    settings={'endpoint':'https://omni.example/v1','model':'omniroute/minimax-combo-m3.1','token':'private-test-token'}
    bound=voice_config_for_request(config, settings)
    assert (bound.fast_agent_base_url,bound.llm_url,bound.llm_model,bound.fast_agent_model)==(
        'https://omni.example/v1','https://omni.example/v1/chat/completions','omniroute/minimax-combo-m3.1','omniroute/minimax-combo-m3.1')
    assert bound.llm_api_key == 'private-test-token'
    assert bound.llm_provider == 'openai-compatible'
    assert (bound.tts_provider, bound.tts_url) == ('qwen-warm', 'http://tts.server')
    assert bound.fast_agent_fallback_enabled is False
    from types import SimpleNamespace
    from universal_userio.voice import agentcall_realtime_bridge as voice
    pipeline=voice.LocalSpeechPipeline(bound)
    requests=[]
    def respond(url, **kwargs):
        requests.append((url,kwargs))
        return ('{"choices":[{"message":{"content":"Ответ модели"}}]}'.encode(), 'application/json')
    monkeypatch.setattr(voice, '_request', respond)
    assert pipeline.reply('Вопрос тестового звонка') == 'Ответ модели'
    request_url, request_kwargs=requests[0]
    assert request_url == 'https://omni.example/v1/chat/completions'
    assert request_kwargs['headers']['Authorization'] == 'Bearer private-test-token'
    assert json.loads(request_kwargs['data'])['model'] == 'omniroute/minimax-combo-m3.1'
    from universal_userio.voice.agentcall_realtime_bridge import VoiceProviderRouter
    router=VoiceProviderRouter(SimpleNamespace(
        fast_agent_model=bound.fast_agent_model, fast_agent_base_url=bound.fast_agent_base_url,
        llm_api_key=bound.llm_api_key, fast_agent_fallback_enabled=bound.fast_agent_fallback_enabled))
    router._probe_primary=lambda: (_ for _ in ()).throw(AssertionError('per-user route must not probe MiniMax origin'))
    route=router._provider_route()
    assert route == ('omniroute/minimax-combo-m3.1','https://omni.example/v1','private-test-token')


@pytest.mark.parametrize('endpoint', ['http://api.example/v1', 'https://user:pass@api.example/v1',
                                      'https://api.example/v1?token=bad'])
def test_voice_config_for_request_rejects_unsafe_endpoints(endpoint):
    from dataclasses import dataclass
    from universal_userio.matrix_call_worker import voice_config_for_request
    @dataclass(frozen=True)
    class Config:
        fast_agent_model: str='server-default'; fast_agent_base_url: str='server-url'
        llm_url: str='llm-url'; llm_api_key: str='server-key'; llm_model: str='server-model'
        llm_provider: str='ollama'; fast_agent_fallback_enabled: bool=True
    with pytest.raises(ValueError,match='invalid per-user'):
        voice_config_for_request(Config(), {'endpoint':endpoint,'model':'model','token':'secret'})


@pytest.mark.parametrize('rate',[8000,48000])
def test_matrix_recording_transcript_is_bound_to_room_and_account(tmp_path,rate):
    import wave
    call_id=str(uuid.uuid4()); folder=tmp_path/call_id;folder.mkdir()
    for track in ('caller','assistant'):
        with wave.open(str(folder/(track+'.wav')),'wb') as audio:
            audio.setparams((1,2,rate,0,'NONE',''));audio.writeframes(b'\0\0'*rate)
    (folder/'manifest.json').write_text(json.dumps({'callId':call_id,'complete':True,'sampleRate':rate,
        'peerFields':{'accountRef':'matrix:owned','peerRef':'!room:hs'}}))
    (folder/'live-transcript.json').write_text(json.dumps({'caller':'Да, слышу.','assistant':'Здравствуйте.'}))
    conv={'id':'conv','source':'matrix:owned','account_ref':'matrix:owned','peer_id':'!room:hs'}
    msg={'source':'matrix:owned','conversation_id':'conv','sender':call_id,'message_id':'ended'}
    audio=call_audio.recording(conv,msg,tmp_path)
    assert [t['transcript'] for t in audio['tracks']]==['Да, слышу.','Здравствуйте.']
    assert audio['tracks'][1]['label']=='ИИ'
    assert audio['duration']==1
    assert call_audio.recording(dict(conv,peer_id='!different:hs'),msg,tmp_path) is None
    assert call_audio.recording(dict(conv,account_ref='matrix:other'),msg,tmp_path) is None

 
@pytest.mark.parametrize("status,answered,stopped,expected", [
    ('accepted', False, False, 'unknown'),
    ('ringing', False, True, 'unknown'),
    ('active', True, True, 'unknown'),
    ('active', True, False, 'unknown'),
    ('completed', True, True, 'completed'),
    ('unanswered', False, False, 'unanswered'),
])
def test_disconnected_transport_requires_terminal_evidence(status, answered, stopped, expected):
    record = dict(status=status, answered=answered, stop_requested=stopped, received_audio_bytes=0)
    assert matrix_calls.settle_disconnected_call(record)['status'] == expected
    assert record['received_audio_bytes'] == 0


@pytest.mark.parametrize('terminal', ['exact', 'missing', 'foreign', 'silent'])
def test_owned_stop_drains_late_terminal_on_real_unix_stream(tmp_path, monkeypatch, terminal):
    """Actual caller manager/socket, synthetic worker only; no provider or device."""
    import asyncio
    socket_path = str(tmp_path/'s')
    voice_id = str(uuid.uuid4())
    service = Mock()
    service._store.default_user_id = 'owner'
    service._store.capability_enabled.return_value = True
    service._store.accounts.return_value = [
        dict(id='matrix:fixture', provider='matrix', enabled=True,
             display_name='@synthetic-a:fixture.invalid', credential_ref='connector:fixture')]
    service._store.ai_settings.return_value = None
    monkeypatch.setattr(matrix_calls.ConnectorSecrets, 'load', lambda *a, **k: {
        'homeserver': 'https://fixture.invalid', 'access_token': 'fixture-only',
        'matrix_user_id': '@synthetic-a:fixture.invalid'})
    monkeypatch.setattr(matrix_calls, 'request_json', lambda *a, **k: {'user_id': '@synthetic-a:fixture.invalid'})
    monkeypatch.setattr(matrix_calls, 'control_route', lambda **_: {
        'execution_host': 'synthetic-only', 'socket_path': socket_path})
    monkeypatch.setenv('USERIO_MATRIX_RTC_AUTH_URL', 'https://fixture.invalid')
    args = dict(user_id='owner', account_ref='matrix:fixture', room_id='!synthetic:fixture.invalid',
                target='@synthetic-b:fixture.invalid', purpose='Synthetic test', request_id='fixture-stop-receipt',
                max_seconds=30, confirm=True)

    async def scenario():
        loop = asyncio.get_running_loop()
        active, finished, peer_done, terminal_generated = (asyncio.Event() for _ in range(4))
        requests, history = [], []

        class ObservedCalls(MatrixCalls):
            def _save(self, record):
                super()._save(record)
                if record['status'] == 'active':
                    loop.call_soon_threadsafe(active.set)

            def _run(self, *args):
                try:
                    super()._run(*args)
                finally:
                    loop.call_soon_threadsafe(finished.set)

            def _emit(self, record, body, direction='system', suffix='status'):
                history.append(suffix)

        async def control(reader, writer):
            try:
                request = json.loads(await reader.readline())
                requests.append(request['call']['call_id'])
                assert request['action'] == 'matrix_transport'
                for event in ('prepared', 'ringing', 'active'):
                    writer.write((json.dumps({'event': event, 'callId': voice_id}) + '\n').encode())
                await writer.drain()
                # Client EOF requests stop. Keep the output side open so the
                # worker can still finalize and report its owned recording.
                assert await reader.read() == b''
                if terminal == 'silent':
                    await finished.wait()  # No EOF or terminal until bounded caller drain ends.
                elif terminal != 'missing':
                    terminal_generated.set()
                    event = {'event': 'ended', 'callId': voice_id if terminal == 'exact' else str(uuid.uuid4()),
                             'received_audio_bytes': 96000}
                    writer.write((json.dumps(event) + '\n').encode())
                    await writer.drain()
            except (BrokenPipeError, ConnectionResetError):
                pass  # Old caller closes both directions before the terminal.
            finally:
                writer.close()
                try:
                    await writer.wait_closed()
                except (BrokenPipeError, ConnectionResetError):
                    pass
                peer_done.set()

        server = await asyncio.start_unix_server(control, path=socket_path)
        calls = ObservedCalls(service, tmp_path/'owned')
        try:
            first = calls.start(**args)
            await asyncio.wait_for(active.wait(), 5)
            assert calls.get(first['call_id'], 'owner')['answered']
            assert calls.stop(first['call_id'], 'owner')['stop_requested'] is True
            if terminal == 'silent':
                await asyncio.wait_for(finished.wait(), 6.5)
                await asyncio.wait_for(peer_done.wait(), 1)
            else:
                await asyncio.wait_for(peer_done.wait(), 5)
                await asyncio.wait_for(finished.wait(), 5)
            final = calls.get(first['call_id'], 'owner')
            replay = calls.start(**args)
            assert requests == [first['call_id']]
            assert replay == final and not calls.active
            assert terminal_generated.is_set() == (terminal in {'exact', 'foreign'})
            if terminal == 'exact':
                assert final['status'] == 'completed', 'late exact ended frame was not consumed'
                assert final['voice_call_id'] == voice_id
                assert final['received_audio_bytes'] == 96000
                assert 'ended' in history
            else:
                assert final['status'] == 'unknown', 'missing or foreign terminal is not completion'
                assert final['received_audio_bytes'] == 0
                assert 'ended' not in history
            assert final['stop_requested'] is True, 'worker save lost the durable stop flag'
        finally:
            server.close()
            await server.wait_closed()

    asyncio.run(scenario())


def test_production_gateway_drains_worker_terminal_after_eof_and_process_exit(tmp_path, monkeypatch):
    """Real Unix boundary + real synthetic child; deterministic delayed relay."""
    import asyncio
    import sys
    from types import SimpleNamespace
    from universal_userio.voice.agentcall_realtime_bridge import CallController

    worker = """import json, signal, sys
request = json.loads(sys.stdin.readline())
call_id = request['call']['call_id']
def terminate(*args):
    print(json.dumps({'event':'ended','callId':call_id,'received_audio_bytes':96000}), flush=True)
    sys.exit(0)
signal.signal(signal.SIGTERM, terminate)
print(json.dumps({'event':'active','callId':call_id}), flush=True)
while True:
    signal.pause()
"""
    real_spawn = asyncio.create_subprocess_exec

    async def scenario():
        terminal_read, exited, release, server_done = (asyncio.Event() for _ in range(4))
        processes = []
        failures = []

        class DelayedOutput:
            def __init__(self, process):
                self.reader = process.stdout

            async def readline(self):
                line = await self.reader.readline()
                if line and json.loads(line)['event'] == 'ended':
                    terminal_read.set()
                    await release.wait()
                return line

        class Process:
            def __init__(self, process):
                self.process = process
                self.stdout = DelayedOutput(process)
                self.stdin = process.stdin

            def __getattr__(self, name):
                return getattr(self.process, name)

            async def wait(self):
                result = await self.process.wait()
                await terminal_read.wait()
                exited.set()
                return result

        async def spawn(*argv, **kwargs):
            assert argv[1:] == ('-m', 'universal_userio.matrix_call_worker')
            process = await real_spawn(sys.executable, '-c', worker,
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                env={'PYTHONUNBUFFERED': '1'})
            processes.append(process)
            return Process(process)

        monkeypatch.setattr(asyncio, 'create_subprocess_exec', spawn)
        controller = object.__new__(CallController)
        from universal_userio.voice.agentcall_gateway_lifecycle import create_voice_gateway_lifecycle
        controller._voice_lifecycle = create_voice_gateway_lifecycle()
        controller.config = SimpleNamespace(request_timeout=1)

        async def handle(reader, writer):
            try:
                request = json.loads(await reader.readline())
                await controller.stream_matrix_transport(request, reader, writer)
            except Exception as error:
                failures.append(type(error).__name__)
            finally:
                server_done.set()

        socket_path = str(tmp_path/'g')
        server = await asyncio.start_unix_server(handle, path=socket_path)
        client = None
        try:
            reader, client = await asyncio.open_unix_connection(socket_path)
            call_id = str(uuid.uuid4())
            client.write((json.dumps({'call': {'call_id': call_id, 'max_seconds': 30},
                                     'rtc_auth_url': 'https://fixture.invalid'}) + '\n').encode())
            await client.drain()
            active = json.loads(await asyncio.wait_for(reader.readline(), 5))
            assert active == {'event': 'active', 'callId': call_id}
            client.write_eof()
            await asyncio.wait_for(exited.wait(), 5)
            # Worker has exited, but its terminal event is still buffered in
            # the real stdout relay. Only after that boundary let it through.
            release.set()
            line = await asyncio.wait_for(reader.readline(), 5)
            await asyncio.wait_for(server_done.wait(), 5)
            assert not failures
            assert len(processes) == 1 and processes[0].returncode == 0
            assert line, 'gateway cancelled terminal relay after worker exit'
            assert json.loads(line) == {'event': 'ended', 'callId': call_id, 'received_audio_bytes': 96000}
            assert await asyncio.wait_for(reader.read(), 5) == b''
        finally:
            release.set()
            if client is not None:
                client.close()
                await client.wait_closed()
            server.close()
            await server.wait_closed()
            for process in processes:
                if process.returncode is None:
                    process.kill()
                    await process.wait()

    asyncio.run(scenario())

def test_worker_snapshot_cannot_erase_durable_stop_requested(tmp_path):
    call_id = str(uuid.uuid4())
    folder = tmp_path/call_id
    folder.mkdir()
    record = {'call_id': call_id, 'user_id': 'owner', 'status': 'active', 'answered': True}
    calls = MatrixCalls(Mock(), tmp_path)
    calls._save(record)
    stopped = matrix_calls.threading.Event()
    calls.active[call_id] = stopped
    assert calls.stop(call_id, 'owner')['stop_requested'] is True
    assert stopped.is_set()
    # A worker event racing the stop still owns its original snapshot.
    record['received_audio_bytes'] = 96000
    calls._save(record)
    durable = calls.get(call_id, 'owner')
    assert durable['received_audio_bytes'] == 96000
    assert durable['stop_requested'] is True

@pytest.mark.parametrize('voice_id,pcm,routed,answered,expected', [
    ('bound', 96000, True, True, {'status': 'completed', 'received_audio_bytes': 96000}),
    ('bound', 0, True, False, {'status': 'unanswered', 'received_audio_bytes': 0}),
    ('bound', True, True, True, {'status': 'completed'}),
    ('bound', 3, True, True, {'status': 'completed'}),
    ('bound', 96002, True, True, {'status': 'completed'}),
    ('bound', 96000, False, True, {'status': 'completed'}),
    ('foreign', 96000, True, True, None),
    (None, 96000, True, True, None),
])
def test_terminal_update_is_exact_and_never_invents_pcm(voice_id, pcm, routed, answered, expected):
    record = dict(voice_call_id='bound', status='active', answered=answered, received_audio_bytes=0)
    before = dict(record)
    assert matrix_calls.terminal_update(record, voice_id, pcm, routed=routed, max_pcm_bytes=96000) == expected
    assert record == before

@pytest.mark.parametrize("mode", ["late_terminal", "missing_active", "active_regression",
                                "selected_exact", "selected_malformed"])
def test_matrix_worker_lifecycle_is_bound_and_terminal_is_monotonic(tmp_path, monkeypatch, mode):
    import asyncio
    import threading
    from unittest.mock import AsyncMock
    voice_id = str(uuid.uuid4())
    call_id = str(uuid.uuid4())
    service = Mock()
    calls = MatrixCalls(service, tmp_path)
    (tmp_path / call_id).mkdir()
    record = dict(call_id=call_id,user_id="owner",status="accepted",answered=False,
                  received_audio_bytes=0,max_seconds=30,control_route={
                      "socket_path":"fixture-only","execution_host":"fixture-only"})
    stop = threading.Event()
    calls.active[call_id] = stop
    monkeypatch.setattr(calls,"_emit",Mock())
    monkeypatch.setenv("USERIO_MATRIX_RTC_AUTH_URL","https://fixture.invalid")
    events = [{"event":"prepared","callId":voice_id}]
    if mode == "missing_active":
        events += [{"event":"active"}]
    else:
        events += [{"event":"active","callId":voice_id}]
    if mode == "active_regression":
        events += [{"event":"ringing","callId":voice_id}]
    events += [{"event":"ended","callId":voice_id,"received_audio_bytes":96000}]
    if mode == "late_terminal":
        events += [{"event":"ringing","callId":voice_id},{"event":"active","callId":voice_id}]
    class Reader:
        async def readline(self):
            return (json.dumps(events.pop(0))+"\n").encode() if events else b""
    class Writer:
        def write(self, data): pass
        async def drain(self): pass
        def close(self): pass
        async def wait_closed(self): pass
    monkeypatch.setattr(matrix_calls.asyncio,"open_unix_connection",AsyncMock(return_value=(Reader(),Writer())))
    selected = []
    if mode.startswith("selected"):
        def evaluate(raw):
            request=json.loads(raw)
            assert request["operation"] == "matrix.call_lifecycle"
            data=request["input"]
            selected.append(data["kind"])
            if data["kind"] == "active":
                result=dict(action="apply",status="active",answered=True,received_audio_bytes=None)
                if mode == "selected_malformed":
                    result["answered"] = 1
            elif data["kind"] == "ended":
                result=dict(action="apply",status="completed",answered=True,received_audio_bytes=96000)
            else:
                assert data["kind"] == "disconnect"
                result=dict(action="apply",status="completed",answered=True,received_audio_bytes=None)
            return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,result=result)).encode()
        monkeypatch.setattr(matrix_calls,"configured_read_evaluator",lambda:evaluate,raising=False)
    calls._run(record,{}, {}, stop)
    final = calls.get(call_id,"owner")
    if mode == "selected_malformed":
        assert final["status"] == "unknown"
        assert final["received_audio_bytes"] == 0
    else:
        assert final["status"] == ("unanswered" if mode == "missing_active" else "completed")
        assert final["answered"] is (mode != "missing_active")
        assert final["received_audio_bytes"] == 96000
    emitted=[call.kwargs.get("suffix") for call in calls._emit.call_args_list]
    assert "ringing" not in emitted
    if mode == "missing_active":
        assert "active" not in emitted
    if mode.startswith("selected"):
        assert selected and selected[0] == "active"
    assert not calls.active


def test_connection_direct_room_uses_verified_matrix_identity_and_two_members(tmp_path, monkeypatch):
    service = Mock()
    service._store.capability_enabled.return_value = True
    service._store.default_user_id = 'owner'
    service._store.accounts.return_value = [{
        'id': 'matrix:fixture', 'provider': 'matrix', 'enabled': True,
        'display_name': 'Readable label, not a Matrix ID', 'credential_ref': 'synthetic'}]
    monkeypatch.setattr(matrix_calls.ConnectorSecrets, 'load', lambda *a, **k: {
        'homeserver': 'https://matrix.example.invalid', 'access_token': 'fixture',
        'matrix_user_id': '@self:example.invalid'})
    members = {'@self:example.invalid': {}, '@peer:example.invalid': {}}
    whoami = {'user_id': '@self:example.invalid'}
    def request(url, token):
        if url.endswith('/whoami'):
            return whoami
        assert url.endswith('/joined_members')
        return {'joined': members}
    monkeypatch.setattr(matrix_calls, 'request_json', request)
    started = []
    monkeypatch.setattr(matrix_calls.threading.Thread, 'start', lambda self: started.append(self))
    calls = MatrixCalls(service, tmp_path)
    args = dict(user_id='owner', account_ref='matrix:fixture', room_id='!r:example.invalid',
                target='@peer:example.invalid', purpose='Synthetic only',
                request_id='credential-bound-room-0001', confirm=True, require_direct_room=True)
    members['@third:example.invalid'] = {}
    with pytest.raises(PermissionError, match='membership mismatch'):
        calls.start(**args)
    members.pop('@third:example.invalid')
    whoami['user_id'] = '@wrong:example.invalid'
    with pytest.raises(ValueError, match='identity changed'):
        calls.start(**args)
    assert not started
    whoami['user_id'] = '@self:example.invalid'
    receipt = calls.start(**args)
    assert receipt['participants'] == ['@peer:example.invalid', '@self:example.invalid']
    assert len(started) == 1
