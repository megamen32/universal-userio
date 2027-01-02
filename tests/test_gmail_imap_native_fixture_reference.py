"""Actual legacy modern Gmail IMAP worker over a synthetic imaplib byte stream."""
import imaplib
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio import account_connections as ac

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/tests/fixtures/gmail_imap_legacy_wire.json"
GREETING=b"* OK fictional IMAP ready\r\n"
BODY=b"From: sender@example.invalid\r\nSubject: fixture\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n"
class MockSocket:
    def __init__(self):
        self.buffer=bytearray(GREETING); self.turns=[]
    def readline(self,limit=-1):
        end=self.buffer.index(b"\n")+1
        if limit>=0: end=min(end,limit)
        return self.read(end)
    def read(self,n=-1):
        if n<0: n=len(self.buffer)
        out=bytes(self.buffer[:n]);del self.buffer[:n];return out
    def sendall(self,data):
        tag, command=data.rstrip(b"\r\n").split(b" ",1)
        if command==b"CAPABILITY": response=b"* CAPABILITY IMAP4rev1\r\n"+tag+b" OK CAPABILITY\r\n"
        elif command.startswith(b"LOGIN "):
            assert command==b'LOGIN fixture@gmail.invalid "fixture-password"'
            response=tag+b" OK LOGIN\r\n"
        elif command==b"EXAMINE INBOX":
            response=b"* 2 EXISTS\r\n* OK [UIDVALIDITY 42] fixture\r\n"+tag+b" OK [READ-ONLY] EXAMINE\r\n"
        elif command==b"UID SEARCH ALL":
            response=b"* SEARCH 21 22\r\n"+tag+b" OK SEARCH\r\n"
        elif command.startswith(b"UID FETCH "):
            _,_,uid,items=command.split(b" ",3); assert uid in (b"21",b"22") and items==b"(BODY.PEEK[])"
            response=b"* 1 FETCH (UID "+uid+b" BODY[] {"+str(len(BODY)).encode()+b"}\r\n"+BODY+b")\r\n"+tag+b" OK FETCH\r\n"
        elif command==b"LOGOUT":
            response=b"* BYE logout\r\n"+tag+b" OK LOGOUT\r\n"
        else: raise AssertionError(command)
        self.turns.append({"command":command.decode(),"response":response.replace(tag+b" ",f"A{len(self.turns)+1:04d} ".encode()).decode()})
        self.buffer.extend(response)
    def close(self): pass
    def shutdown(self,*_): pass
class Mailbox(imaplib.IMAP4):
    def open(self,host="",port=143,timeout=None):
        self.host=host;self.port=port;self.sock=MockSocket();self.file=self.sock

def reference(monkeypatch,prior,capture=None):
    sockets=[]; received=[]; written=[]
    def factory(host,port,**kw):
        assert (host,port,kw["timeout"])==("imap.gmail.com",993,12)
        assert kw["ssl_context"].check_hostname and kw["ssl_context"].verify_mode==2
        client=Mailbox(host,port,timeout=kw["timeout"]);sockets.append(client.sock);return client
    class Store:
        def user_preference(self,key,*,user_id):
            assert (key,user_id)==("source_cursor:email:fixture","fixture-owner");return prior
        def set_user_preference(self,key,value,*,user_id):
            assert (key,user_id)==("source_cursor:email:fixture","fixture-owner");written.append(value)
    def receive(message,*,route_id,user_id,account_ref):
        assert (route_id,user_id,account_ref)==("email-read-only","fixture-owner","email:fixture")
        received.append(message.message_id)
        if capture is not None:
            capture.append({k:getattr(message,k) for k in ("sender","body","received_at","reconciliation")})
    monkeypatch.setattr(ac.ssl,"create_default_context",lambda:SimpleNamespace(check_hostname=True,verify_mode=2))
    monkeypatch.setattr(ac.imaplib,"IMAP4_SSL",factory)
    ac.UserAccountPoller(SimpleNamespace(_store=Store(),receive=receive),vault=object()).poll_imap({
        "user_id":"fixture-owner","account_id":"email:fixture","host":"imap.gmail.com","port":993,
        "username":"fixture@gmail.invalid","password":"fixture-password"})
    return {"greeting":GREETING.decode(),"turns":sockets[0].turns,"received":received,"candidate":written[-1] if written else prior}

def test_legacy_actual_modern_gmail_imap_wire(monkeypatch):
    cases={key:reference(monkeypatch,prior) for key,prior in (("initial",None),("existing","42:21"),("reset","41:999"))}
    assert cases==json.loads(FIXTURE.read_text())
