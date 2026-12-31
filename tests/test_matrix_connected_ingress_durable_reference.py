"""Actual connected Matrix ordinary room ingress, no live provider."""
import hashlib
from pathlib import Path
from universal_userio import account_connections as ac
from universal_userio.channels.matrix import MatrixReader
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
def test_actual_matrix_multiroom_opaque_cursor_and_unknown_kind(tmp_path,monkeypatch):
    store=SQLiteUserIOStore(tmp_path/"fictional-matrix.db")
    try:
        user=store.default_user_id
        own="@owner:fixture.invalid"; host="https://fixture.invalid"
        account="matrix:"+hashlib.sha256((user+"\0"+host+"\0"+own).encode()).hexdigest()[:28]
        store.register_account(account_id=account,provider="matrix",display_name=own,can_read=True,can_reply=False,credential_ref="connector:aaaaaaaaaaaaaaaaaaaaaaaa",user_id=user)
        store.bind_channel_route(user_id=user,source=account,route_id="matrix-read-only")
        service=UserIOService(store,object(),object())
        event=lambda event_id,sender,body,time:{"type":"m.room.message","event_id":event_id,"sender":sender,"origin_server_ts":time,"content":{"msgtype":"m.text","body":body}}
        raw={"next_batch":"opaque:/+?=sync","rooms":{"join":{
            "!one:fixture.invalid":{"timeline":{"events":[event("$one","@sender:fixture.invalid","  hello  ",1000),event("$two",own,"own reply",2000)]}},
            "!two:fixture.invalid":{"timeline":{"events":[event("$three","@sender:fixture.invalid","other room",3000)]}}}}}
        class Reader(MatrixReader):
            def poll(self,cursor,*,limit):
                return super().poll(cursor,limit=limit,data=raw)
        monkeypatch.setattr(ac,"MatrixReader",Reader)
        # No crypto, no network runner; the actual Matrix reader consumes fixture.
        monkeypatch.setenv("USERIO_MATRIX_CRYPTO_ACCOUNTS","")
        worker=ac.UserAccountPoller(service,vault=object())
        worker.poll_matrix({"user_id":user,"account_id":account,"homeserver":host,"access_token":"fictional-token","matrix_user_id":own})
        rows=store._connection.execute("SELECT id,source,account_ref,peer_id,conversation_key,conversation_kind,route_id FROM conversations WHERE user_id=? ORDER BY peer_id",(user,)).fetchall()
        expected=[]
        for room in ("!one:fixture.invalid","!two:fixture.invalid"):
            key=account+":"+room
            cid="conv_"+hashlib.sha256((user+"\0"+key).encode()).hexdigest()[:24]
            expected.append((cid,account,account,room,key,"unknown","matrix-read-only"))
        assert [tuple(row) for row in rows]==expected
        messages=store._connection.execute("SELECT message_id,body,direction FROM messages ORDER BY message_id").fetchall()
        assert [tuple(row) for row in messages]==[("!one:fixture.invalid:$one","  hello  ","incoming"),("!one:fixture.invalid:$two","own reply","outgoing"),("!two:fixture.invalid:$three","other room","incoming")]
        assert store.user_preference("source_cursor:"+account,user_id=user)=="opaque:/+?=sync"
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events WHERE eligible=1").fetchone()[0]==0
        # Known persisted kind is not overwritten by subsequent unknown hint.
        store._connection.execute("UPDATE conversations SET conversation_kind='group' WHERE peer_id='!one:fixture.invalid'")
        store._connection.commit()
        raw["next_batch"]="opaque-next"
        worker.poll_matrix({"user_id":user,"account_id":account,"homeserver":host,"access_token":"fictional-token","matrix_user_id":own})
        assert store._connection.execute("SELECT conversation_kind FROM conversations WHERE peer_id='!one:fixture.invalid'").fetchone()[0]=="group"
        assert store.user_preference("source_cursor:"+account,user_id=user)=="opaque-next"
        source=(ROOT/"rust/userio-read-store/src/configured_inbound_cursor.rs").read_text()
        assert "SelectedPageCursor::Matrix" in source
    finally:
        store.close()


def test_actual_matrix_one_page_original_and_replacements_preserve_final_body(tmp_path,monkeypatch):
    store=SQLiteUserIOStore(tmp_path/"fictional-matrix-edits.db")
    try:
        user=store.default_user_id
        own="@owner:fixture.invalid"; host="https://fixture.invalid"; sender="@sender:fixture.invalid"
        account="matrix:"+hashlib.sha256((user+"\0"+host+"\0"+own).encode()).hexdigest()[:28]
        store.register_account(account_id=account,provider="matrix",display_name=own,can_read=True,can_reply=False,credential_ref="connector:aaaaaaaaaaaaaaaaaaaaaaaa",user_id=user)
        store.bind_channel_route(user_id=user,source=account,route_id="matrix-read-only")
        service=UserIOService(store,object(),object())
        room="!room:fixture.invalid"
        original={"type":"m.room.message","event_id":"$original","sender":sender,"origin_server_ts":1000,"content":{"msgtype":"m.text","body":"original"}}
        def edit(id,body,ts):
            return {"type":"m.room.message","event_id":id,"sender":sender,"origin_server_ts":ts,"content":{"msgtype":"m.text","body":"* "+body,"m.relates_to":{"rel_type":"m.replace","event_id":"$original"},"m.new_content":{"msgtype":"m.text","body":body}}}
        data={"next_batch":"next-edit","rooms":{"join":{room:{"timeline":{"events":[original,edit("$edit1"," first edit ",2000),edit("$edit2"," final edit ",3000)]}}}}}
        class Reader(MatrixReader):
            def poll(self,cursor,*,limit):return super().poll(cursor,limit=limit,data=data)
        monkeypatch.setattr(ac,"MatrixReader",Reader)
        monkeypatch.setenv("USERIO_MATRIX_CRYPTO_ACCOUNTS","")
        ac.UserAccountPoller(service,vault=object()).poll_matrix({"user_id":user,"account_id":account,"homeserver":host,"access_token":"fictional-token","matrix_user_id":own})
        rows=store._connection.execute("SELECT message_id,sender,body,edited_at FROM messages").fetchall()
        assert len(rows)==1 and tuple(rows[0])[:3]==(room+":$original",sender,"final edit")
        assert rows[0][3]>0
        assert store._connection.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==1
        assert store.user_preference("source_cursor:"+account,user_id=user)=="next-edit"
        source=(ROOT/"rust/userio-read-store/src/configured_inbound_page.rs").read_text()
        assert "matrix_sequence" in source and "messages[index]" in source
    finally:
        store.close()
