"""Actual modern Gmail selected IMAP publishes only body, not MIME attachments."""
import json, hashlib
from pathlib import Path
from types import SimpleNamespace
import test_gmail_imap_native_fixture_reference as wire
from universal_userio import account_connections as ac
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/tests/fixtures/gmail_connected_attachment_legacy.json"

def test_legacy_actual_modern_gmail_multipart_attachment_body_only(tmp_path,monkeypatch):
    cases=json.loads(FIXTURE.read_text())
    store=SQLiteUserIOStore(tmp_path/"fictional-gmail-attachment.db")
    try:
        user=store.default_user_id
        suffix=hashlib.sha256((user+"\0imap.gmail.com\0fixture@gmail.invalid").encode()).hexdigest()[:28]
        account="email:"+suffix
        store.register_account(account_id=account,provider="email",display_name="fixture@gmail.invalid",can_read=True,can_reply=False,credential_ref="connector:aaaaaaaabbbbbbbbcccccccc",user_id=user)
        store.bind_channel_route(user_id=user,source=account,route_id="email-read-only")
        store.set_user_preference("source_cursor:"+account,"42:20",user_id=user)
        service=UserIOService(store,object(),object())
        old_send=wire.MockSocket.sendall
        def send(socket,data):
            if b"UID FETCH 21 " in data:
                monkeypatch.setattr(wire,"BODY",cases["ordinary_with_attachment"]["raw"].encode())
            elif b"UID FETCH 22 " in data:
                monkeypatch.setattr(wire,"BODY",cases["attachment_only"]["raw"].encode())
            return old_send(socket,data)
        monkeypatch.setattr(wire.MockSocket,"sendall",send)
        monkeypatch.setattr(ac.ssl,"create_default_context",lambda:SimpleNamespace(check_hostname=True,verify_mode=2))
        monkeypatch.setattr(ac.imaplib,"IMAP4_SSL",lambda host,port,**kw:wire.Mailbox(host,port,timeout=kw["timeout"]))
        ac.UserAccountPoller(service,vault=object()).poll_imap({"user_id":user,"account_id":account,"host":"imap.gmail.com","port":993,"username":"fixture@gmail.invalid","password":"fixture-password"})
        bodies=store._connection.execute("SELECT body FROM messages ORDER BY message_id").fetchall()
        assert [row[0] for row in bodies]==[cases[k]["body"] for k in ("ordinary_with_attachment","attachment_only")]
        assert store._connection.execute("SELECT COUNT(*) FROM message_attachments").fetchone()[0]==0
        assert store.user_preference("source_cursor:"+account,user_id=user)=="42:22"
    finally:
        store.close()
