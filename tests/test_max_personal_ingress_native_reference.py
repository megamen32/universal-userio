"""Actual legacy personal MAX normalized ingress over fictional history."""
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio import max_accounts as ac

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-max-adapter/tests/fixtures/max_personal_ingress_legacy.json"
ROWS=[
 {"id":9223372036854775808,"sender":77,"text":"  own body  ","time":1000,"updateTime":1500,"cid":12345,"link":{"type":"REPLY","message":{"id":42}}},
 {"id":2,"sender":88,"text":"incoming equal","time":2000},
 {"id":3,"sender":88,"text":"fresh","time":3000},
]
def case(monkeypatch,peer,kind,title,prior,rows,stored=()):
    accepted=[];cursor=[]
    key=f"max-personal:max:77:{peer}"
    class Client:
        def connect(self):return {"profile":{"contact":{"id":77}}}
        def chats(self,*,count):assert count==100;return [{"id":peer,"type":kind,"title":title}]
        def history(self,selected,*,backward,before=None):
            assert (selected,backward,before)==(str(peer),100,None)
            return list(rows)
        def close(self):pass
    class Store:
        def user_preference(self,k,*,user_id):
            assert (k,user_id)==(key,"fixture-owner");return prior
        def message(self,k,*,source,user_id):
            assert source=="max" and user_id=="fixture-owner"
            return {"message_id":k} if k in stored else None
        def set_user_preference(self,k,v,*,user_id):
            assert (k,user_id)==(key,"fixture-owner");cursor.append(v)
    def receive(message,*,route_id,user_id,account_ref):
        assert (route_id,user_id,account_ref)==("max","fixture-owner","max:77")
        accepted.append({k:getattr(message,k) for k in ("message_id","sender","body","received_at","edited_at","direction","peer_id","conversation_kind","conversation_title","provider_reply_to","reconciliation")}|{"attachments_present":bool(message.attachments)})
    monkeypatch.setattr(ac,"native_client",lambda *_:Client())
    ac.poll_personal_max(SimpleNamespace(_store=Store(),receive=receive),{"user_id":"fixture-owner","account_id":"max:77","max_user_id":"77","token":"fictional-token","device_id":"fictional-device"})
    return {"peer":peer,"chat":{"id":peer,"type":kind,"title":title},"raw_rows":sorted(rows,key=lambda r:int(r.get("time") or 0)),"prior":prior,"stored":list(stored),"candidate":int(cursor[-1]) if cursor else None,"accepted":accepted}
def reference(monkeypatch):
    return {
       "current":case(monkeypatch,0,"DIALOG","Избранное","2000",ROWS,("max:77|0:2",)),
       "initial":case(monkeypatch,0,"DIALOG","Избранное",None,ROWS),
       "group":case(monkeypatch,-9,"GROUP","Group",None,[{"id":23,"sender":88,"text":"group message","time":4000}]),
       "attachment":case(monkeypatch,0,"DIALOG","Избранное",None,[{"id":24,"sender":88,"text":"with file","time":4000,"attaches":[{"_type":"FILE","fileId":4}]}]),
       "skipped":case(monkeypatch,0,"DIALOG","Избранное",None,[ROWS[2],{"id":25,"sender":88,"text":"   ","time":5000}]),
    }
def test_actual_legacy_personal_max_ingress(monkeypatch):
    assert reference(monkeypatch)==json.loads(FIXTURE.read_text())
