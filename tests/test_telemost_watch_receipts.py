"""Synthetic watcher receipts: no call, provider, or real recording."""
import copy
import hashlib
import io
import wave

import pytest

from universal_userio import messenger_max_media
from universal_userio.telemost import meetings as meeting_module

IDENTITY = "00000000-0000-0000-0000-0000000000a1"
OWNER = "fixture-owner"
BASE = {"id": IDENTITY, "owner": OWNER, "request_id": "fictional-request-0001",
        "url": "https://fixture.invalid/meeting", "max_seconds": 60}
TRACK = {"index": 1, "filename": "track-1.wav", "bytes": 0}
PREFIX = b"\x01\x02" * (16000 * 45)
TAIL = b"\x03\x04" * (16000 * 45)


def receipt(status, tracks):
    return dict(BASE, status=status, tracks=copy.deepcopy(tracks))


def configure(tmp_path, monkeypatch, initial, replies):
    monkeypatch.setattr(meeting_module, "configured_read_evaluator", lambda: None)
    monkeypatch.setattr(meeting_module.time, "sleep", lambda _: None)
    meetings = meeting_module.Meetings(None, tmp_path)
    meetings._save(initial)
    meetings.active.add(IDENTITY)
    sent, archived, calls = [], [], []
    def remote(payload):
        calls.append(payload)
        assert payload == {"op":"get","id":IDENTITY,"owner":OWNER}
        return copy.deepcopy(next(replies))
    def emit(record, body, suffix):
        sent.append((record["id"],record["owner"],suffix))
        record["conversation_id"]="fixture-owned-chat"
    monkeypatch.setattr(meetings, "_remote", remote)
    monkeypatch.setattr(meetings, "_emit", emit)
    monkeypatch.setattr(meetings, "_archive", lambda record: archived.append(copy.deepcopy(record)))
    return meetings, sent, archived, calls


def test_live_cursor_and_transcripts_survive_worker_snapshots_and_final_receipt(tmp_path, monkeypatch):
    initial=receipt("accepted",[])
    worker=[receipt("recording",[TRACK]),receipt("recording",[TRACK]),
            receipt("recorded",[dict(TRACK,bytes=len(PREFIX)+len(TAIL)+44)])]
    meetings,sent,archived,calls=configure(tmp_path,monkeypatch,initial,iter(worker))
    cursors,recognitions=[],[]
    def pending(record,track,cursor):
        cursors.append(cursor)
        return PREFIX if cursor==0 else TAIL if cursor==len(PREFIX) else b""
    def transcribe(data,mime,*,diarize):
        assert mime=="audio/wav" and diarize is True
        with wave.open(io.BytesIO(data),"rb") as wav:
            pcm=wav.readframes(wav.getnframes())
        recognitions.append((len(pcm),hashlib.sha256(pcm).hexdigest()))
        return {"transcript":"fictional", "diarization":{"speaker_text":"fictional speaker"}}
    monkeypatch.setattr(meetings,"_pending",pending)
    monkeypatch.setattr(messenger_max_media,"transcribe",transcribe)
    meetings._watch(IDENTITY,OWNER)
    assert cursors==[0,len(PREFIX)]
    assert recognitions==[(len(p),hashlib.sha256(p).hexdigest()) for p in (PREFIX,TAIL)]
    assert len(archived)==1 and len(calls)==3
    assert archived[0]["tracks"][0]["pending_offset"]==len(PREFIX)+len(TAIL)
    assert [t["offset"] for t in archived[0]["tracks"][0]["transcripts"]]==[0,45]
    assert archived[0]["conversation_id"]=="fixture-owned-chat"
    assert [x[2] for x in sent]==["status-recording","live-1-0","live-1-45","status-recorded"]
    assert meetings.get(IDENTITY,OWNER)["tracks"][0]["pending_offset"]==len(PREFIX)+len(TAIL)
    assert IDENTITY not in meetings.active


@pytest.mark.parametrize("field,value",[
    ("id","00000000-0000-0000-0000-0000000000ff"),("owner","outside-owner"),
    ("request_id","fictional-request-9999"),("url","https://fixture.invalid/other"),("max_seconds",90),
    ("status","outside-status"),("status",["malformed"]),
])
def test_foreign_worker_receipt_never_saves_emits_or_archives_it(tmp_path,monkeypatch,field,value):
    prefix=dict(TRACK,pending_offset=2,transcripts=[{"text":"local fragment"}])
    initial=receipt("recording",[prefix])
    foreign=receipt("recorded",[TRACK]);foreign[field]=value
    meetings,sent,archived,_=configure(tmp_path,monkeypatch,initial,iter([foreign]))
    meetings._watch(IDENTITY,OWNER)
    assert not sent and not archived
    saved=meetings.get(IDENTITY,OWNER)
    assert saved["status"]=="unknown" and saved["tracks"]==initial["tracks"]
    assert saved["owner"]==OWNER and saved["id"]==IDENTITY
    assert not (tmp_path/"00000000-0000-0000-0000-0000000000ff").exists()
    assert IDENTITY not in meetings.active


@pytest.mark.parametrize("tracks",[
    [], [{"index":1,"filename":"renamed.wav"}], [TRACK,TRACK],
    [{"index":2,"filename":"track-2.wav"}], [{"index":0,"filename":"track-0.wav"}],
])
def test_disappearing_renamed_or_duplicate_track_refuses_without_losing_cursor(tmp_path,monkeypatch,tracks):
    prior=dict(TRACK,pending_offset=2,transcripts=[{"text":"local fragment"}])
    initial=receipt("recording",[prior])
    meetings,sent,archived,_=configure(tmp_path,monkeypatch,initial,iter([receipt("recorded",tracks)]))
    meetings._watch(IDENTITY,OWNER)
    assert not sent and not archived
    saved=meetings.get(IDENTITY,OWNER)
    assert saved["status"]=="unknown" and saved["tracks"]==initial["tracks"]
    assert IDENTITY not in meetings.active


def test_native_track_plan_only_receives_keys_and_local_fields_cannot_be_injected(tmp_path,monkeypatch):
    first=dict(TRACK,pending_offset=2,transcripts=[{"text":"local fixture"}],archived=True)
    old=receipt("recording",[{"index":2,"filename":"track-2.wav"},first])
    old["conversation_id"]="local-owned"
    new=receipt("recording",[dict(TRACK,pending_offset=999,transcripts=[{"text":"remote injection"}]),
                              {"index":3,"filename":"track-3.wav","pending_offset":999,"archived":True},
                              {"index":2,"filename":"track-2.wav"}])
    new["conversation_id"]="remote-injection"
    meetings=meeting_module.Meetings(None,tmp_path)
    marker=object()
    calls=[]
    monkeypatch.setattr(meeting_module,"configured_read_evaluator",lambda:marker)
    def evaluate(selected,operation,payload):
        assert selected is marker and operation=="telemost.plan_watch_tracks"
        assert payload=={"previous":[{"index":2,"filename":"track-2.wav"},{"index":1,"filename":"track-1.wav"}],
                         "current":[{"index":1,"filename":"track-1.wav"},{"index":3,"filename":"track-3.wav"},
                                    {"index":2,"filename":"track-2.wav"}]}
        calls.append(payload)
        return {"previous_indices":[1,None,0]}
    monkeypatch.setattr(meeting_module,"evaluate_result",evaluate)
    merged=meetings._merge_watch_receipt(old,new)
    assert len(calls)==1 and merged["conversation_id"]=="local-owned"
    assert merged["tracks"][0]["pending_offset"]==2
    assert merged["tracks"][0]["transcripts"]==first["transcripts"]
    assert merged["tracks"][0]["archived"] is True
    assert merged["tracks"][1]=={"index":3,"filename":"track-3.wav"}
    assert old["tracks"][1]==first and new["tracks"][0]["pending_offset"]==999
    for invalid in ({"previous_indices":[0,None,1]}, {"previous_indices":[1,None,None]},
                    {"previous_indices":[1,True,0]}, {"previous_indices":[1,None,0],"extra":1}):
        monkeypatch.setattr(meeting_module,"evaluate_result",lambda *args, v=invalid:v)
        with pytest.raises(ValueError):meetings._merge_watch_receipt(old,new)


def test_same_request_lookup_after_unknown_preserves_local_cursor_without_rejoining(tmp_path,monkeypatch):
    import uuid
    args={"user_id":OWNER,"url":"https://telemost.yandex.ru/j/12345678901234",
          "request_id":"fictional-request-0001","max_seconds":60}
    identity=str(uuid.uuid5(uuid.NAMESPACE_URL,"userio:telemost:"+OWNER+":"+args["request_id"]))
    local={"id":identity,"owner":OWNER,"url":args["url"],"request_id":args["request_id"],
           "max_seconds":args["max_seconds"],"status":"unknown",
           "tracks":[dict(TRACK,pending_offset=2,transcripts=[{"text":"local transcript"}])],
           "conversation_id":"local-chat"}
    worker=dict(local,status="recording",tracks=[TRACK])
    worker.pop("conversation_id")
    meetings=meeting_module.Meetings(None,tmp_path)
    meetings._save(local)
    monkeypatch.setattr(meeting_module,"configured_read_evaluator",lambda:None)
    monkeypatch.setattr(meetings,"_command",lambda:[])
    monkeypatch.setattr(meeting_module.threading,"Thread",
                        lambda **kw:type("Thread",(),{"start":lambda self:None})())
    operations=[]
    def remote(payload):
        operations.append(payload["op"])
        assert payload["op"]=="lookup" and payload["id"]==identity and payload["owner"]==OWNER
        return {"id":identity,"owner":OWNER,"found":True,"meeting":copy.deepcopy(worker)}
    monkeypatch.setattr(meetings,"_remote",remote)
    result=meetings.start(**args)
    assert operations==["lookup"]
    assert result["tracks"]==local["tracks"] and result["conversation_id"]=="local-chat"
    assert meetings.get(identity,OWNER)["tracks"]==local["tracks"]


def test_lost_local_record_releases_watcher_reservation(tmp_path,monkeypatch):
    meetings=meeting_module.Meetings(None,tmp_path)
    meetings.active.add(IDENTITY)
    monkeypatch.setattr(meetings,"_remote",lambda *args:pytest.fail("remote without local record"))
    meetings._watch(IDENTITY,OWNER)
    assert IDENTITY not in meetings.active

@pytest.mark.parametrize("valid", [False, True])
def test_shared_archive_receipt_validates_exact_resume_before_replacing_file(tmp_path, monkeypatch, valid):
    """The common recorder uses the native cursor decision before publishing."""
    from universal_userio import recording
    pcm = b"\x01\x02"*4
    output = io.BytesIO()
    with wave.open(output, "wb") as wav:
        wav.setnchannels(1); wav.setsampwidth(2); wav.setframerate(16000)
        wav.writeframes(pcm)
    data = output.getvalue()
    record = receipt("recorded", [dict(TRACK, bytes=len(data),
                    sha256=hashlib.sha256(data).hexdigest(), pending_offset=2)])
    meetings = meeting_module.Meetings(None, tmp_path)
    meetings._save(record)
    archived = tmp_path/IDENTITY/"track-1.wav"
    archived.write_bytes(b"previous verified file")
    monkeypatch.setattr(meetings, "_audio_to_file", lambda record,track,out:out.write(data))
    marker = object()
    seen, recognized = [], []
    monkeypatch.setattr(recording, "configured_read_evaluator", lambda:marker)
    def evaluate(selected, operation, payload):
        assert selected is marker and operation == "telemost.plan_archive_resume"
        seen.append(payload)
        return {"start_frame":1 if valid else 2}
    monkeypatch.setattr(recording, "evaluate_result", evaluate)
    def transcribe(data, mime, *, diarize):
        with wave.open(io.BytesIO(data),"rb") as wav:
            recognized.append(wav.readframes(wav.getnframes()))
        return {"transcript":"synthetic","diarization":{}}
    monkeypatch.setattr(messenger_max_media,"transcribe",transcribe)
    meetings._archive(record)
    assert seen == [{"pending_offset":2,"total_frames":4}]
    if valid:
        assert archived.read_bytes()==data and recognized==[pcm[2:]]
        assert record["tracks"][0]["pending_offset"]==len(pcm)
    else:
        assert archived.read_bytes()==b"previous verified file" and recognized==[]
        assert record["tracks"][0]["transcription_status"]=="failed"


def test_shared_telemost_projection_never_uses_worker_supplied_destination(tmp_path):
    registrations, emitted = [], []
    class Store:
        def register_account(self, **kw): registrations.append(kw)
    class Service:
        _store = Store()
        def receive(self, message, **kw):
            emitted.append((message,kw)); return "owned-conversation",None
    meetings = meeting_module.Meetings(Service(),tmp_path)
    record = receipt("recording", [])
    record.update(account_ref="foreign-account",provider="foreign-provider",
                  route_id="foreign-route",credential_ref="foreign-credential",
                  conversation_title="foreign-title")
    meetings._emit(record,"synthetic","status-recording")
    assert registrations == [{"account_id":"telemost","provider":"telemost",
        "display_name":"Яндекс Телемост","can_read":True,"can_reply":False,
        "credential_ref":"telemost:guest-recorder","user_id":OWNER}]
    message, kw = emitted[0]
    assert kw=={"route_id":"telemost","user_id":OWNER,"account_ref":"telemost"}
    assert message.source=="telemost" and message.conversation_title=="Встреча Телемоста"
