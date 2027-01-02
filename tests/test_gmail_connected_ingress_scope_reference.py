"""Actual synthetic connected Gmail ingress preserves legacy empty peer/key."""
import hashlib
from types import SimpleNamespace
import test_gmail_imap_native_fixture_reference as wire
from universal_userio import account_connections as ac
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

def test_actual_connected_gmail_legacy_peer_key_and_cursor(tmp_path,monkeypatch):
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    try:
        user=store.default_user_id
        suffix=hashlib.sha256((user+"\0imap.gmail.com\0fixture@gmail.invalid").encode()).hexdigest()[:28]
        account="email:"+suffix
        store.register_account(account_id=account,provider="email",display_name="fixture@gmail.invalid",can_read=True,can_reply=False,credential_ref="connector:aaaaaaaabbbbbbbbcccccccc",user_id=user)
        store.bind_channel_route(user_id=user,source=account,route_id="email-read-only")
        service=UserIOService(store,object(),object())
        monkeypatch.setattr(ac.ssl,"create_default_context",lambda:SimpleNamespace(check_hostname=True,verify_mode=2))
        def factory(host,port,**kw):
            assert (host,port,kw["timeout"])==("imap.gmail.com",993,12)
            return wire.Mailbox(host,port,timeout=kw["timeout"])
        monkeypatch.setattr(ac.imaplib,"IMAP4_SSL",factory)
        ac.UserAccountPoller(service,vault=object()).poll_imap({"user_id":user,"account_id":account,"host":"imap.gmail.com","port":993,"username":"fixture@gmail.invalid","password":"fixture-password"})
        row=store._connection.execute("SELECT source,account_ref,peer_id,sender,conversation_key FROM conversations WHERE user_id=?",(user,)).fetchone()
        assert tuple(row)==(account,account,"","sender@example.invalid",account+":sender@example.invalid")
        key=account+":sender@example.invalid"
        expected="conv_"+hashlib.sha256((user+"\0"+key).encode()).hexdigest()[:24]
        policy=store._connection.execute("SELECT id,route_id,identity_id,response_mode,conversation_kind FROM conversations WHERE user_id=?",(user,)).fetchone()
        assert tuple(policy)==(expected,"email-read-only",None,"approve","direct")
        keys=store._connection.execute("SELECT source,message_id,direction FROM messages WHERE user_id=? ORDER BY message_id",(user,)).fetchall()
        assert [tuple(r) for r in keys]==[(account,account+":42:21","incoming"),(account,account+":42:22","incoming")]
        assert store.user_preference("source_cursor:"+account,user_id=user)=="42:22"
    finally:
        store.close()
