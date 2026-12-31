from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from universal_userio.auto_replies import AutoReplyRules

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"
CORE=RUST.parents[1]/"userio-core/src"

def test_actual_legacy_keyword_preview_unicode_literal_and_no_mutation():
    db=sqlite3.connect(":memory:");db.row_factory=sqlite3.Row
    db.executescript("CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,route_id TEXT);INSERT INTO conversations VALUES('owner','c','max','max:10','route');")
    store=SimpleNamespace(_lock=RLock(),_connection=db,accounts=lambda user_id:[{"id":"max:10","enabled":True,"capabilities":["reply"]}])
    rules=AutoReplyRules(SimpleNamespace(_store=store))
    for pattern,sample,flags,expected in [("ПРИВЕТ","привет","i",True),("Straße","STRASSE","i",True),("é","e\u0301","i",False),("Hello","hello","",False),("A","a","i",True)]:
        result=rules.preview("owner",{"conversation_id":"c","sample_text":sample,"rule":{"match_type":"keyword","pattern":pattern,"flags":flags,"reply_text":" reply ","enabled":True}})
        assert result["matched"] is expected
        assert result["rule_id"] is None
        assert result["reply_text"]==("reply" if expected else None)
    assert db.execute("SELECT COUNT(*) FROM auto_reply_rules").fetchone()[0]==0
    assert db.execute("SELECT COUNT(*) FROM auto_reply_deliveries").fetchone()[0]==0

def test_actual_native_preview_and_consumer_share_pinned_literal_fold():
    pure=(CORE/"auto_reply_keyword.rs").read_text()
    assert "default_full_casefold(" in pure and ".contains(" in pure
    assert ".nfkc(" not in pure and ".to_ascii_lowercase(" not in pure
    engine=(RUST/"auto_reply_rule_mutation.rs").read_text()
    assert "preview_auto_reply_rules(" in engine and '"live_send_available":false' in engine
    assert "keyword_matches(" in engine
    worker=(RUST/"configured_post_ingress_consumer.rs").read_text()
    assert "keyword_matches(" in worker and "pattern.is_ascii()" not in worker
    raw=(RUST/"native_raw_auto_reply_rules.rs").read_text()
    assert 'path=="/v1/auto-replies/preview"' in raw and "preview_auto_reply_rules(" in raw
    assert "store.connection.unchecked_transaction()" in raw
    assert raw.index("preview_auto_reply_rules(")<raw.index("writer.transaction_with_behavior(")
