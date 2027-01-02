import ast
import re
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/attachment_upsert_source.rs"
KEYS=("kind","content_type","filename","size","src","attachment_id","provider_ref",
      "transcript","transcription_status","transcription_model","provider_media_id")
DEFAULTS=("doc","application/octet-stream","attachment-3",12,None,None,None,None,None,None,None)


def observed_upsert(existing,skip=True,attachment=None):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="upsert_attachment")
    calls=[]
    class Cursor:
        def fetchone(self):
            return existing
    class MockConnection:
        def __enter__(self):
            return self
        def __exit__(self,*_):
            return False
        def execute(self,sql,args):
            if "SELECT * FROM message_attachments" in sql:
                assert args==("fictional-owner","local","fictional-key",3)
                calls.append(("lookup",))
                return Cursor()
            assert "INSERT OR REPLACE INTO message_attachments" in sql
            calls.append(("legacy-statement"," ".join(sql.split()),args))
    ns={"nullcontext":nullcontext}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),str(LEGACY),"exec"),ns)
    store=SimpleNamespace(_user=lambda _: "fictional-owner",_lock=nullcontext(),_connection=MockConnection(),
                          _invalidate_message_summary=lambda *_:calls.append(("summary",)))
    # Only nonsecret descriptor metadata, no file ref, bytes, URL or transcript.
    ns[fn.name](store,source="local",message_id="fictional-key",
                attachment=attachment or {"idx":3,"size":"12"},user_id="fictional-owner",
                skip_unchanged=skip,_in_transaction=True)
    return calls


def test_exact_fixed_placeholder_contract_and_nonsecret_defaults():
    calls=observed_upsert(None)
    assert calls[:2]==[("lookup",),("summary",)]
    native=re.search(r'const UPSERT_ATTACHMENT:\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    assert calls[2]==("legacy-statement"," ".join(native.split()),
                      ("fictional-owner","local","fictional-key",3,*DEFAULTS))


def test_equal_skip_is_noop_legacy_equal_replace_has_no_summary_change():
    previous=dict(zip(KEYS,DEFAULTS))
    assert observed_upsert(previous,True)==[("lookup",)]
    calls=observed_upsert(previous,False)
    assert calls[0]==("lookup",) and len(calls)==2 and calls[1][0]=="legacy-statement"


def test_changed_metadata_requests_legacy_replace_and_summary_but_native_withholds():
    previous=dict(zip(KEYS,DEFAULTS))
    previous["transcription_status"]="fictional-status-marker"
    calls=observed_upsert(previous,True)
    assert calls[:2]==[("lookup",),("summary",)]
    assert calls[2][0]=="legacy-statement"
