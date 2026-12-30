"""Exact additive attachment metadata DDL; synthetic SQLite, no media or bootstrap."""
import ast
from pathlib import Path
import re
import sqlite3

import pytest

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store"
FIXTURE = NATIVE / "tests/fixtures/attachment_metadata_schema_legacy.sql"


def native_statements():
    source = (NATIVE / "src/attachment_metadata_schema_migration.rs").read_text()
    ddl = re.findall(r'"(ALTER TABLE main.message_attachments ADD COLUMN [^"]+)"', source)
    assert len(ddl) == 4
    return ddl


def test_native_additive_statements_match_exact_legacy_fixed_column_loop():
    declarations = ("transcript TEXT", "transcription_status TEXT", "transcription_model TEXT", "provider_media_id TEXT")
    legacy = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    loops = [n for n in ast.walk(legacy) if isinstance(n, ast.For) and isinstance(n.iter, ast.Tuple)
             and tuple(e.value for e in n.iter.elts if isinstance(e, ast.Constant)) == declarations]
    assert len(loops) == 1
    assert "ALTER TABLE message_attachments ADD COLUMN" in ast.unparse(loops[0])
    assert [ddl.replace("main.message_attachments", "message_attachments") for ddl in native_statements()] == [
        "ALTER TABLE message_attachments ADD COLUMN " + column for column in declarations
    ]


def exact_column_sql():
    source = (NATIVE / "src/attachment_metadata_schema_migration.rs").read_text()
    match = re.search(r'r#"(SELECT type,"notnull",dflt_value,pk,hidden[\s\S]+?)"#', source)
    assert match
    return match.group(1)


def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript(FIXTURE.read_text())
    return db


def apply_fixed_sql(db):
    # Execute exact fixed native DDL + metadata SQL. The actual Rust
    # transaction/helper has separate synthetic tests, not run here.
    column_sql = exact_column_sql()
    with db:
        db.execute("BEGIN IMMEDIATE")
        for ddl in native_statements():
            name = ddl.split(" ADD COLUMN ", 1)[1].split()[0]
            if db.execute(column_sql, (name,)).fetchone() is None:
                db.execute(ddl)
            if db.execute(column_sql, (name,)).fetchone() != ("TEXT", 0, None, 0, 0):
                raise ValueError("incompatible nullable metadata column")


def base_rows(db):
    return db.execute(
        "SELECT user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref "
        "FROM message_attachments ORDER BY user_id,idx"
    ).fetchall()


def test_additive_null_defaults_preserve_rows_and_current_schema_no_change():
    db = fixture()
    before = base_rows(db)
    changes = db.total_changes
    apply_fixed_sql(db)
    assert base_rows(db) == before
    assert db.total_changes == changes
    assert db.execute("SELECT transcript,transcription_status,transcription_model,provider_media_id FROM message_attachments").fetchall() == [
        (None,None,None,None), (None,None,None,None)
    ]
    version = db.execute("PRAGMA main.schema_version").fetchone()[0]
    apply_fixed_sql(db)
    assert db.execute("PRAGMA main.schema_version").fetchone()[0] == version
    assert base_rows(db) == before
    db.close()


def test_partial_legacy_and_old_explicit_column_compatibility():
    db = fixture()
    db.executescript("ALTER TABLE message_attachments ADD COLUMN transcript TEXT;"
                     "ALTER TABLE message_attachments ADD COLUMN transcription_status TEXT;"
                     "ALTER TABLE message_attachments ADD COLUMN transcription_model TEXT;")
    db.execute("UPDATE message_attachments SET transcript='fictional-note',transcription_status='fixture' WHERE user_id='fictional-owner-a'")
    db.commit()
    apply_fixed_sql(db)
    assert db.execute("SELECT transcript,transcription_status,provider_media_id FROM message_attachments WHERE user_id='fictional-owner-a'").fetchone() == ("fictional-note","fixture",None)
    db.execute("""INSERT OR REPLACE INTO message_attachments
        (user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
         transcript,transcription_status,transcription_model)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
        ("fictional-owner-a","fictional-channel","fictional-message",0,"document","application/octet-stream",
         "fictional-old-client.bin",None,None,None,None,"fictional-old-note","fixture",None))
    db.commit()
    assert db.execute("SELECT transcript,provider_media_id FROM message_attachments WHERE user_id='fictional-owner-a'").fetchone() == ("fictional-old-note",None)
    assert db.execute("SELECT filename FROM message_attachments WHERE user_id='fictional-owner-b'").fetchone()[0] == "fictional-two.bin"
    db.close()


@pytest.mark.parametrize("change", [
    "ALTER TABLE message_attachments ADD COLUMN provider_media_id INTEGER",
    "ALTER TABLE message_attachments ADD COLUMN provider_media_id TEXT NOT NULL DEFAULT ''",
])
def test_late_wrong_shape_rolls_back_earlier_additive_columns(change):
    db = fixture()
    db.execute(change)
    db.commit()
    before = db.execute("PRAGMA main.table_info(message_attachments)").fetchall()
    rows = base_rows(db)
    version = db.execute("PRAGMA main.schema_version").fetchone()[0]
    with pytest.raises(ValueError, match="incompatible nullable metadata column"):
        apply_fixed_sql(db)
    assert db.execute("PRAGMA main.table_info(message_attachments)").fetchall() == before
    assert db.execute("PRAGMA main.schema_version").fetchone()[0] == version
    assert base_rows(db) == rows
    db.close()
