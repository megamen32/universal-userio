"""Selected HTTPS voice transport with only a fictional protected CA and synthetic PCM."""
import audioop
from dataclasses import replace
from pathlib import Path
import ssl
import sys
import types
import urllib.request
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_qwen_warm_http import fixture_wav,PCM as TTS_PCM
from test_rust_voice_stt_http import PCM as STT_PCM,fixture_digital_silence
from test_rust_voice_stt_sse import Stream


CA_FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-provider-http/tests/fixtures/semantic_fictional_ca.pem"


@pytest.fixture
def protected_ca(monkeypatch,tmp_path):
    path=tmp_path/"fixture.pem"
    content=CA_FIXTURE.read_bytes()
    path.write_bytes(content);path.chmod(0o600)
    monkeypatch.setenv("SSL_CERT_FILE",str(path))
    monkeypatch.setenv("SSL_CERT_DIR",str(tmp_path/"absent-ca-dir"))
    monkeypatch.setattr(urllib.request,"getproxies",lambda:{})
    return path,content


def install(monkeypatch):
    bridge=fixtures.bridge
    seen=[];wav=fixture_wav();streams=[]
    def stt(*args):
        seen.append(("stt",args));return 200,b'{"text":"fixture","served_model":"large-fixture"}'
    def sse(*args):
        seen.append(("sse",args));stream=Stream([("transcript.text.delta","fixture"),("transcript.text.done"," fixture done ")])
        streams.append(stream);return 200,stream
    def warm(*args):
        seen.append(("warm",args));return 200,wav
    def site(*args):
        seen.append(("site",args));return 200,wav
    module=types.SimpleNamespace(evaluate=lambda _:None,
        voice_digital_silence=fixture_digital_silence,
        speech_pcm_resample=lambda data,source,target,state:audioop.ratecv(data,2,1,source,target,state),
        speech_wav_decode=lambda raw:(TTS_PCM,24000),
        speech_stt_http=stt,speech_stt_http_stream=sse,speech_warm_tts_http=warm,speech_qwen_site_http=site)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)
    return seen,streams


def test_actual_https_voice_routes_retain_exact_protected_legacy_roots(protected_ca,monkeypatch):
    bridge=fixtures.bridge
    _,ca=protected_ca
    seen,streams=install(monkeypatch)
    config=replace(bridge.BackendConfig.from_environment(),stt_url="https://fixture.invalid/transcribe",
                   stt_api_key="fixture-key",stt_model="fixture-model",stt_stream=False,language="ru",
                   tts_url="https://fixture.invalid/synthesize",tts_provider="qwen-warm",tts_engine="fixture-engine",
                   tts_uid="fixture-uid",request_timeout=8.5)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        result=bridge.LocalSpeechPipeline(config).transcribe(STT_PCM)
        assert result=="fixture" and not result.rough
        deltas=[]
        stream_result=bridge.LocalSpeechPipeline(replace(config,stt_stream=True)).transcribe(STT_PCM,on_delta=deltas.append)
        assert stream_result=="fixture done" and deltas==["fixture"] and streams[0].closed==1
        warm=bridge.LocalSpeechPipeline(config).synthesize("fixture")
        site=bridge.LocalSpeechPipeline(replace(config,tts_provider="qwen-site")).synthesize("fixture")
        monkeypatch.setenv("AGENTCALL_TTS_SILERO_URL","https://fixture.invalid/silero")
        controller=bridge.CallController.__new__(bridge.CallController)
        silero=controller._synthesize_silero("fixture")
    assert bytes(warm)==bytes(site)==bytes(silero)==TTS_PCM
    assert [kind for kind,_ in seen]==["stt","sse","warm","site","warm"]
    assert seen[0][1][-2:]==(8.5,ca) and seen[1][1][-2:]==(8.5,ca)
    assert seen[2][1]==(config.tts_url,"fixture",config.tts_engine,8.5,ca)
    assert seen[3][1]==(config.tts_url,"fixture",config.tts_engine,config.tts_uid,8.5,ca)
    assert seen[4][1]==("https://fixture.invalid/silero","fixture","silero",10,ca)


@pytest.mark.parametrize("reason",["capath","symlink","writable","proxy","custom_context","missing","extra_pem"])
def test_https_unproven_existing_trust_refuses_before_native_or_legacy(protected_ca,monkeypatch,tmp_path,reason):
    bridge=fixtures.bridge
    path,_=protected_ca
    seen,_=install(monkeypatch)
    if reason=="capath":
        directory=tmp_path/"lazy-ca-dir";directory.mkdir()
        monkeypatch.setenv("SSL_CERT_DIR",str(directory))
    elif reason=="symlink":
        alias=tmp_path/"alias.pem";alias.symlink_to(path)
        monkeypatch.setenv("SSL_CERT_FILE",str(alias))
    elif reason=="writable":
        path.chmod(0o666)
    elif reason=="proxy":
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"https":"http://fixture-proxy.invalid"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    elif reason=="custom_context":
        monkeypatch.setattr(ssl,"_create_default_https_context",lambda:pytest.fail("unreviewed context must not run"))
    elif reason=="missing":
        monkeypatch.delenv("SSL_CERT_FILE")
    elif reason=="extra_pem":
        path.write_bytes(path.read_bytes()+b"\n-----BEGIN OTHER-----\nYWJj\n-----END OTHER-----\n")
    config=replace(bridge.BackendConfig.from_environment(),stt_url="https://fixture.invalid/transcribe",stt_stream=False)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native STT"):
            bridge.LocalSpeechPipeline(config).transcribe(STT_PCM)
    assert seen==[]
