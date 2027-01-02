from pathlib import Path
import sqlite3,re

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_max_attachment_phase_and_retained_readback():
    page=(RUST/"configured_inbound_page.rs").read_text()
    assert "MaxIngressAttachment" in page
    assert page.index("prepare_attachment_page(")<page.index("apply_row(")<page.index("apply_attachment_page(")
    assert "verify_attachment_page" in page
    effect=(RUST/"configured_inbound_attachment.rs").read_text()
    assert "UPSERT_ATTACHMENT" in effect and "provider_ref" in effect

def test_actual_legacy_attachment_replace_and_exact_stale_delete_rollback():
    db=sqlite3.connect(":memory:")
    db.execute("CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx))")
    source=(RUST/"attachment_upsert_source.rs").read_text()
    insert=re.search(r'const UPSERT_ATTACHMENT: &str = "(.*?)";',source,re.S).group(1)
    delete=(RUST/"inbound_attachment_stale_delete.sql").read_text()
    ref=str({"chat_id":"20","message_id":"30"})
    row=("owner","max","max:10|20:30",0,"photo","application/octet-stream","attachment-0",42,None,"7",ref,None,None,None,None)
    db.execute(insert,row);db.execute(insert,("other",*row[1:]));db.commit()
    db.execute("BEGIN")
    changed=(*row[:6],"changed.jpg",*row[7:])
    assert db.execute(insert,changed).rowcount==1
    assert db.execute(delete,("owner","max:10|20:30",0)).rowcount==1
    assert db.execute("SELECT user_id,filename FROM message_attachments").fetchall()==[("other","attachment-0")]
    db.rollback()
    assert db.execute("SELECT user_id,filename FROM message_attachments ORDER BY user_id").fetchall()==[("other","attachment-0"),("owner","attachment-0")]

def test_public_sticker_query_unreserved_aligned_with_provider():
    effect=(RUST/"configured_inbound_attachment.rs").read_text()
    assert "b'~'" in effect
    assert "b'/'" not in effect and "i.oneme.ru/getSmile" in effect
