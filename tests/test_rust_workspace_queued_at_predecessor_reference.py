"""Exact legacy queued_at metadata and timestamp backfill on toy rows only."""
from pathlib import Path
import re
import sqlite3
import textwrap
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_actual_pending_metadata_stage_and_global_backfill_stays_blocked():
    text=(RUST/"workspace_queued_at_migration.rs").read_text()
    assert "ALTER TABLE main.workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 0" in text
    assert "UPDATE main.workspace_events SET queued_at=?1" in text
    assert "MissingGlobalWriterCustody" in text and "MissingAllOwnerQueueSnapshot" in text
    assert "MissingSameTransactionProof" in text
    assert re.search(r"&(?:'\w+ )?ExistingBootstrapObservation",text)
    assert "sampled_at.is_finite()" in text
    stage=text.split("pub(crate) fn stage_workspace_queued_at_metadata(",1)[1].split("pub(crate) fn propose_global_queued_at_backfill(",1)[0]
    assert "BACKFILL_TEMPLATE" not in stage and "ADD_QUEUED_AT" in stage
    body=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert body.index("stage_workspace_queued_at_metadata(tx)")<body.index("stage_workspace_batches_base(tx)")
    assert "MissingPostBasePhase::WorkspaceEventBackfillAndQueueTime" in body
    assert "queued_at" in (RUST/"workspace_secretary_base_schema.rs").read_text()

def legacy_block():
    text=STORE.read_text()
    start=text.index('            columns = {r["name"]',text.index("self._backfill_workspace_events()"))
    end=text.index('            self._connection.execute("""CREATE TABLE IF NOT EXISTS workspace_batches',start)
    return textwrap.dedent(text[start:end])

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,
       message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL DEFAULT 0,
       reconciled INTEGER NOT NULL DEFAULT 0,UNIQUE(user_id,source,message_id));
      CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
      INSERT INTO workspace_events(user_id,source,message_id,conversation_id)
       VALUES('fixture-owner','fixture','m1','c1'),('fixture-other','fixture','m1','c2');
    """)
    return db

def test_missing_column_samples_once_for_all_fictional_owners_and_rolls_back():
    db=fixture()
    try:
        calls=[]
        def sample():
            calls.append(1)
            return 42.5
        db.execute("BEGIN")
        exec(compile(legacy_block(),str(STORE),"exec"),{"self":SimpleNamespace(_connection=db),"time":SimpleNamespace(time=sample)})
        assert calls==[1]
        assert [tuple(row) for row in db.execute("SELECT user_id,queued_at FROM workspace_events ORDER BY seq")]==[("fixture-owner",42.5),("fixture-other",42.5)]
        assert [tuple(row)[2:5] for row in db.execute("PRAGMA table_info(workspace_events)") if row["name"]=="queued_at"]==[("REAL",1,"0")]
        db.rollback()
        assert "queued_at" not in [row["name"] for row in db.execute("PRAGMA table_info(workspace_events)")]
        assert db.execute("SELECT COUNT(*) FROM workspace_events").fetchone()[0]==2
    finally:
        db.close()

def test_existing_column_even_zero_never_resampled_or_rewritten():
    db=fixture()
    try:
        db.execute("ALTER TABLE workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 0")
        db.execute("UPDATE workspace_events SET queued_at=73.25 WHERE user_id='fixture-other'")
        db.commit()
        def unexpected():
            raise AssertionError("existing column must never sample clock")
        exec(compile(legacy_block(),str(STORE),"exec"),{"self":SimpleNamespace(_connection=db),"time":SimpleNamespace(time=unexpected)})
        assert [row[0] for row in db.execute("SELECT queued_at FROM workspace_events ORDER BY seq")]==[0.0,73.25]
    finally:
        db.close()

def test_exact_later_append_matches_shared_base_catalogue_variant():
    text=(RUST/"workspace_secretary_base_schema.rs").read_text()
    table=re.search(r'const WORKSPACE_TABLE: &str = r#"(.*?)"#;',text,re.S).group(1)
    def norm(sql):
        return "".join(sql.split()).lower().rstrip(";")
    for ddl in [table,table.replace("eligible INTEGER NOT NULL DEFAULT 0,\n                reconciled INTEGER NOT NULL DEFAULT 0,",
            "reconciled INTEGER NOT NULL DEFAULT 0,\n                eligible INTEGER NOT NULL DEFAULT 0,")]:
        with sqlite3.connect(":memory:") as db:
            db.execute(ddl)
            before=norm(db.execute("SELECT sql FROM sqlite_schema WHERE name='workspace_events'").fetchone()[0])
            db.execute("ALTER TABLE workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 0")
            after=norm(db.execute("SELECT sql FROM sqlite_schema WHERE name='workspace_events'").fetchone()[0])
            assert after==before.replace("unique(user_id,source,message_id)","queued_atrealnotnulldefault0,unique(user_id,source,message_id)",1)
