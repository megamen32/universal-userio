import json
from pathlib import Path
from universal_userio.provider_readback import max_client_id_readback
BODY="fictional original"
CID=123456
def row(mid, **extra):
    return {"id":mid,"sender":77,"text":BODY,"time":100+mid,**extra}
def exact(mid, **extra):
    return {**row(mid),"cid":CID,"type":"USER",**extra}
class Client:
    def __init__(self,pages,details):
        self.pages=list(pages);self.details=details;self.calls=[]
    def history(self,peer,*,backward,before):
        self.calls.append(["history",peer,backward,before])
        return self.pages.pop(0)
    def get_message(self,*,chat_id,message_id):
        self.calls.append(["get_message",chat_id,message_id])
        return self.details.get(message_id,{})
def test_native_original_readback_fixture_matches_legacy():
    cases=[
     ("exact",[[row(5)]],{"5":exact(5)},"5"),
     ("missing_cid",[[row(5)]],{"5":row(5)},None),
     ("foreign_cid",[[row(5)]],{"5":exact(5,cid=7)},None),
     ("wrong_owner",[[row(5)]],{"5":exact(5,sender=78)},None),
     ("no_edited",[[row(5)]],{"5":exact(5,updateTime=999)},None),
     ("no_attachment",[[row(5,attaches=["fixture"])]],{},None),
     ("ambiguous",[[row(5),row(6)]],{"5":exact(5),"6":exact(6)},None),
     ("duplicate_seen",[[row(5),row(5)]],{"5":exact(5)},"5"),
     ("candidate_budget",[[row(i) for i in range(1,10)]],{str(i):row(i) for i in range(1,10)},None),
     ("paged",[[{"id":i,"sender":1,"text":"not ours","time":1000+i} for i in range(1,101)],[row(5)]],{"5":exact(5)},"5"),
    ]
    out=[]
    for name,pages,details,expected in cases:
        c=Client(pages,details)
        got=max_client_id_readback(c,peer_id="0",own_id="77",client_id=CID,body=BODY)
        assert got==expected,(name,got,expected)
        out.append(dict(name=name,pages=pages,details=details,expected=expected,calls=c.calls))
    fixture=Path(__file__).resolve().parents[1] / "rust/userio-max-adapter/tests/fixtures/max_original_readback_legacy.json"
    assert json.loads(fixture.read_text()) == out
