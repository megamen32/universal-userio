"""Synthetic transport contract, no telephony or provider effects."""
import asyncio
import io
import struct
import wave
import json
import uuid
import pytest
from test_voice_engine_turn_timing_regression import bridge

@pytest.mark.parametrize("rate,kind", [(8000,0x10),(16000,0x12),(48000,0x16)])
def test_media_round_trip_ingress_vad_stt_and_egress(monkeypatch,tmp_path,rate,kind):
    frame=struct.pack("<%dh"%(rate//50), *([1000,-1000]*(rate//100)))
    silence=bytes(len(frame))
    class Writer:
        sample_rate=rate
        paces_audio=True
        def __init__(self):self.packets=[]
        def write(self,data):self.packets.append(data)
        async def drain(self):pass
    from universal_userio.voice.agentcall_recording import CallRecorder, RecordingWriter
    async def scenario():
        wire=b"".join(bridge.pack_audiosocket_frame(kind,p) for p in (frame,frame,silence))+bridge.pack_audiosocket_frame(0)
        q=asyncio.Queue();utterances=asyncio.Queue();hung=asyncio.Event()
        rec=CallRecorder(str(uuid.uuid4()),"incoming",{},tmp_path,clock=lambda:0,sample_rate=rate)
        await bridge.pump_audio(bridge.BytesReader(wire),q,hung,recorder=rec,media_rate=rate)
        await bridge.capture_remote_audio(q,utterances,bridge.TurnDetector(end_silence_frames=1))
        pcm=await utterances.get()
        assert pcm==frame*2 and pcm.sample_rate==rate
        assert await utterances.get() is None
        captured=[]
        def multipart(fields,key,name,body):captured.append(body);return b"body","type"
        monkeypatch.setattr(bridge,"_multipart",multipart)
        monkeypatch.setattr(bridge,"_request",lambda *a,**kw:(b'{"text":"ok"}',{}))
        pipeline=bridge.LocalSpeechPipeline(bridge.BackendConfig.from_environment())
        assert pipeline.transcribe(pcm)=="ok"
        with wave.open(io.BytesIO(captured[0]),"rb") as wav:
            assert wav.getframerate()==48000
            assert abs(wav.getnframes()-1920)<=6
            assert len(set(struct.unpack("<%dh"%wav.getnframes(),wav.readframes(wav.getnframes()))))>1
        writer=Writer()
        await bridge.send_pcm_stream(RecordingWriter(writer,rec),iter((bridge.SpeechPCM(frame,rate,1.0),)),asyncio.Event())
        assert writer.packets==[bridge.pack_audiosocket_frame(kind,frame)]
        manifest=json.loads(rec.finish().read_text())
        assert manifest["sampleRate"]==rate and manifest["complete"]
        for file in ("caller.wav","assistant.wav"):
            with wave.open(str(rec.path/file),"rb") as wav:
                assert wav.getframerate()==rate
                assert wav.readframes(rate//50)==frame
    asyncio.run(scenario())

def test_wideband_rejects_mislabeled_narrowband_and_partial_sample():
    async def scenario():
        for kind,payload in [(0x10,bytes(320)),(0x12,b"x")]:
            q=asyncio.Queue();hung=asyncio.Event()
            with pytest.raises(ValueError,match="media"):
                await bridge.pump_audio(bridge.BytesReader(bridge.pack_audiosocket_frame(kind,payload)),q,hung,media_rate=16000)
            assert await q.get() is None
            assert hung.is_set()
    asyncio.run(scenario())

def test_default_preserves_legacy_narrowband(monkeypatch):
    monkeypatch.delenv("AGENTCALL_AUDIOSOCKET_SAMPLE_RATE",raising=False)
    assert bridge.BackendConfig.from_environment().audiosocket_sample_rate==8000
    async def scenario():
        wire=bridge.pack_audiosocket_frame(0x10,b"\x01\x02"*160)+bridge.pack_audiosocket_frame(0)
        q=asyncio.Queue()
        await bridge.pump_audio(bridge.BytesReader(wire),q,asyncio.Event())
        pcm=await q.get()
        assert pcm==b"\x01\x02"*160 and pcm.sample_rate==8000
    asyncio.run(scenario())
