"""Host dialplan Answer→AudioSocket→Hangup: no container Asterisk executable.

Actual voice turn loop with isolated existing fixture; no sockets/providers/device.
"""
from pathlib import Path
import types
import unittest
from dataclasses import replace
from unittest.mock import AsyncMock, Mock, patch
import test_voice_engine_fast_agent as fixtures
from universal_userio.voice.agentcall_bridge import controller as control, session


BRIDGE = types.SimpleNamespace(words={"asked": "Соединяю.", "no_answer": "Не отвечает.", "dot_left": "Ушёл."})


class IncomingHostContract(unittest.IsolatedAsyncioTestCase):
    async def scenario(self, mode, *, explicit=False, host_prepared=True, dot=None, matrix_inbound=False, phone_listener=None, named_dot_route=False):
        fixture=fixtures.CallPeerSnapshotTests();fixture.setUp()
        for action,args,kwargs in fixture._cleanups:self.addCleanup(action,*args,**kwargs)
        fixture._cleanups.clear()
        original=fixtures.bridge.handle_call
        cli_answer=AsyncMock(side_effect=FileNotFoundError('/usr/sbin/asterisk')) if host_prepared else AsyncMock(return_value=True)
        cli_hangup=AsyncMock(side_effect=FileNotFoundError('/usr/sbin/asterisk')) if host_prepared else AsyncMock()
        answer=AsyncMock(return_value=True);hangup=AsyncMock();closed=[]
        async def incoming_handle(reader,writer,broker,config,prepared,**kwargs):
            prepared={k:replace(v,agent_context={'call_mode':mode},host_answered_incoming=host_prepared, dot=dot, matrix_inbound_transport=matrix_inbound, named_dot_route=named_dot_route) for k,v in prepared.items()}
            class Writer:
                def close(self):closed.append(True);writer.close()
                async def wait_closed(self):await writer.wait_closed()
            with patch.object(session,'wait_for_sip_answer',cli_answer),patch.object(session,'request_asterisk_hangup',cli_hangup):
                return await original(reader,Writer(),broker,config,prepared,
                    answer_gate=answer if explicit else None,hangup=hangup if explicit else None)
        import sys, types
        listener = phone_listener if phone_listener is not None else Mock()
        phone = types.SimpleNamespace(PhoneKeys=lambda: listener)
        with patch.dict(sys.modules, {"agentcall_phone_keys": phone}), patch.object(fixtures.bridge,'handle_call',side_effect=incoming_handle):
            events,_,_=await fixture.scenario(incoming=True)
        return events,cli_answer,cli_hangup,answer,hangup,closed

    async def test_incoming_owner_uses_already_answered_host_transport(self):
        result=await self.scenario('incoming')
        events,cli_answer,cli_hangup,_,_,closed=result
        self.assertIn('Начало.',[e.get('text') for e in events])
        self.assertIn('Сервис работает.',[e.get('text') for e in events])
        self.assertEqual(events[-1]['event'],'ended');self.assertTrue(closed)
        cli_answer.assert_not_awaited();cli_hangup.assert_not_awaited()

    async def test_owner_route_requires_host_owned_opt_in_and_preserves_fallback(self):
        import sys, types
        for address, repeat, expected in ((None, False, 0), (BRIDGE, False, 1), (BRIDGE, True, 0)):
            talk = AsyncMock(return_value="no_answer")
            dot = types.SimpleNamespace(talk_to_dot=talk, wants_assistant=lambda: repeat)
            with patch.dict(sys.modules, {"agentcall_dot": dot}):
                events, *_ = await self.scenario("incoming", dot=address)
            self.assertEqual(talk.await_count, expected)
            self.assertEqual(events[-1]["event"], "ended")

    async def test_matrix_dot_never_starts_physical_phone_keys(self):
        import sys, types
        for matrix_inbound in (True, False):
            listener = Mock()
            talk = AsyncMock(return_value="no_answer")
            dot = types.SimpleNamespace(talk_to_dot=talk, wants_assistant=lambda: False)
            with patch.dict(sys.modules, {"agentcall_dot": dot}):
                await self.scenario("incoming", dot=BRIDGE,
                                    matrix_inbound=matrix_inbound, phone_listener=listener)
            talk.assert_awaited_once()
            self.assertIs(talk.await_args.kwargs["phone"], None if matrix_inbound else listener)
            if matrix_inbound:
                listener.start.assert_not_called()
                listener.close.assert_not_called()
            else:
                listener.start.assert_called_once()
                listener.close.assert_called_once()

    async def test_named_route_fallback_stays_guest_and_does_not_consume_owner_redial(self):
        import sys, types
        listener=Mock()
        talk=AsyncMock(return_value="no_answer")
        redial=Mock(return_value=True)
        module=types.SimpleNamespace(talk_to_dot=talk,wants_assistant=redial)
        with patch.dict(sys.modules,{"agentcall_dot":module}), patch.object(session,"qa_guest_promotion",side_effect=AssertionError("named route must remain guest")):
            events,*_=await self.scenario("incoming_guest",dot=BRIDGE,
                                         phone_listener=listener,named_dot_route=True)
        talk.assert_awaited_once()
        self.assertIs(talk.await_args.kwargs["phone"],None)
        self.assertFalse(talk.await_args.kwargs["remember_redial"])
        redial.assert_not_called()
        listener.start.assert_not_called()
        listener.close.assert_not_called()
        self.assertEqual(events[-1]["event"],"ended")

    async def test_incoming_guest_also_avoids_container_cli(self):
        events,cli_answer,cli_hangup,_,_,closed=await self.scenario('incoming_guest')
        self.assertIn('Начало.',[e.get('text') for e in events]);self.assertTrue(closed)
        cli_answer.assert_not_awaited();cli_hangup.assert_not_awaited()

    async def test_explicit_provider_gate_and_hangup_still_run(self):
        _,cli_answer,cli_hangup,answer,hangup,_=await self.scenario('incoming',explicit=True)
        answer.assert_awaited_once();hangup.assert_awaited_once()
        cli_answer.assert_not_awaited();cli_hangup.assert_not_awaited()

    async def test_body_incoming_mode_without_host_provenance_keeps_sip_gate(self):
        _,cli_answer,cli_hangup,_,_,_=await self.scenario('incoming',host_prepared=False)
        cli_answer.assert_awaited_once();cli_hangup.assert_awaited_once()

    def test_only_incoming_server_preparation_stamps_provenance(self):
        bridge=fixtures.bridge
        config=bridge.BackendConfig.from_environment()
        controller=bridge.CallController(config,{})
        pcm=b'\xe8\x03'*30000
        with patch.object(Path,'read_bytes',return_value=b'fixture-wav'),patch.object(control, 'wav_to_native_pcm',return_value=pcm),patch.object(control, 'load_wait_prompts',return_value=(('Жду.',pcm),)):
            result=controller.prepare_incoming('')
        self.assertTrue(controller.prepared_calls[result['call_id']].host_answered_incoming)

    def test_incoming_greeting_follows_existing_asset_root(self):
        import os
        with patch.dict(os.environ,{'AGENTCALL_ASSET_ROOT':'/var/lib/agentcall'},clear=True):
            self.assertEqual(fixtures.bridge.BackendConfig.from_environment().incoming_greeting_wav,
                             '/var/lib/agentcall/incoming-greeting.wav')

    def test_explicit_incoming_greeting_ref_takes_precedence(self):
        import os
        with patch.dict(os.environ,{'AGENTCALL_ASSET_ROOT':'/var/lib/agentcall',
                                    'AGENTCALL_INCOMING_GREETING_WAV':'/etc/userio-voice/greeting.wav'},clear=True):
            self.assertEqual(fixtures.bridge.BackendConfig.from_environment().incoming_greeting_wav,
                             '/etc/userio-voice/greeting.wav')

    def test_legacy_incoming_greeting_ref_is_preserved(self):
        import os
        with patch.dict(os.environ,{},clear=True):
            self.assertEqual(fixtures.bridge.BackendConfig.from_environment().incoming_greeting_wav,
                             '/usr/local/lib/agentcall/incoming-greeting.wav')

    def test_prepare_incoming_reads_owner_and_guest_assets_from_data_root(self):
        import os,sys,tempfile,types,wave
        from pathlib import Path
        with tempfile.TemporaryDirectory() as folder:
            for name in ('incoming-greeting.wav','incoming-guest-greeting.wav'):
                with wave.open(str(Path(folder)/name),'wb') as wav:
                    wav.setparams((1,2,8000,0,'NONE','not compressed'))
                    wav.writeframes(b'\xe8\x03\x18\xfc'*16000)
            dot=types.SimpleNamespace(phone_dot=lambda:BRIDGE)
            with patch.dict(sys.modules,{'agentcall_dot':dot}),patch.dict(os.environ,{'AGENTCALL_ASSET_ROOT':folder,'AGENTCALL_OUTBOUND_TARGET':'+79990000001'},clear=True),patch.object(control,'load_wait_prompts',return_value=(('Жду.',b'\xe8\x03'*30000),)):
                controller=fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(),{})
                for caller,mode in (('+79990000001','incoming'),('','incoming_guest')):
                    receipt=controller.prepare_incoming(caller)
                    prepared=controller.prepared_calls[receipt['call_id']]
                    self.assertEqual(prepared.agent_context['call_mode'],mode)
                    self.assertEqual(prepared.dot, BRIDGE if mode == 'incoming' else None)
                    self.assertTrue(prepared.greeting_pcm);self.assertTrue(prepared.host_answered_incoming)

from test_voice_engine_fast_agent import isolate_voice_engine
