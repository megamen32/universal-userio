"""One-snapshot synthetic SQL and actual legacy mixed message candidate pages.

Not a production query or an auth/effect adapter. Both arms are unioned before
the single global ORDER/LIMIT/OFFSET; never merge independently paged results.
"""
import json
from pathlib import Path
import sqlite3

from universal_userio.search import _exact_message_rows, _fts_terms, _message_scope

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
BUCKETS = json.loads((FIXTURES / "search_exact_union.json").read_text())["buckets"]
TOKENS = ["needle", "gamma"]
ATTACHMENT_ARM = (ROOT / "rust/userio-read-store/src/search_attachment_exact.sql").read_text()

# Synthetic reference statement: identify document IDs once, then apply one
# logical message scope and one global page. No content is selected.
UNION_QUERY = """
WITH found AS (
 SELECT d.id FROM search_fts f CROSS JOIN search_documents d ON d.id=f.rowid
 WHERE search_fts MATCH :exact AND d.user_id=:owner
   AND instr(d.text,:t1)>0 AND instr(d.text,:t2)>0
 UNION
 SELECT d.id FROM attachment_search_fts f
 CROSS JOIN attachment_search_text a ON a.rowid=f.rowid
 CROSS JOIN message_attachments ma ON ma.user_id=a.user_id AND ma.source=a.source
    AND ma.message_id=a.message_id AND ma.idx=a.idx
 CROSS JOIN messages m ON m.user_id=a.user_id AND m.source=a.source AND m.message_id=a.message_id
 CROSS JOIN search_documents d ON d.message_rowid=m.rowid AND d.user_id=m.user_id
 WHERE attachment_search_fts MATCH :exact AND a.user_id=:owner
   AND instr(a.text,:t1)>0 AND instr(a.text,:t2)>0
)
SELECT d.id,m.received_at FROM found
 JOIN search_documents d ON d.id=found.id
 JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
 JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
 WHERE d.user_id=:owner AND m.user_id=:owner AND d.kind='message'
 AND m.deleted_at IS NULL AND m.conversation_id=c.id AND m.source=c.source
 AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)
 AND (:source IS NULL OR CASE
   WHEN :source IN ('mail','email','gmail') THEN c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%'
   WHEN :source='matrix' THEN c.source='matrix' OR c.source LIKE 'matrix:%'
   ELSE c.source=:source END)
 AND (:account IS NULL OR c.account_ref=:account)
 AND (:ids IS NULL OR c.id IN (SELECT value FROM json_each(:ids)))
 ORDER BY m.received_at DESC,d.id DESC LIMIT :limit OFFSET :offset
"""


def test_exact_mixed_union_before_page_matches_legacy_and_pure_fixture():
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        for name in ("search_exact_page.sql", "search_attachment_exact.sql", "search_exact_union.sql"):
            db.executescript((FIXTURES / name).read_text())
        exact, _ = _fts_terms(TOKENS)
        for bucket in BUCKETS:
            where, args = _message_scope(
                None,user_id="fixture-a",source=bucket["source"],
                account_ref=bucket["account"],conversation_ids=bucket["ids"] or [],
            )
            # Confirm the complete fixture body stream is exactly legacy.
            body = _exact_message_rows(None,where,args,TOKENS,offset=0,limit=200,db=db,
                                       exact_match=exact,include_attachments=False)
            assert [[r["document_id"],r["received_at"]] for r in body] == bucket["body"]
            attachment = db.execute(ATTACHMENT_ARM, (
                "fixture-a", exact, json.dumps(TOKENS),
                bucket["source"], bucket["account"],
                None if bucket["ids"] is None else json.dumps(bucket["ids"]),
                None, 200, 0,
            )).fetchall()
            assert [[r[0],r[4]] for r in attachment] == bucket["attachment"]
            for page in bucket["pages"]:
                legacy = _exact_message_rows(None,where,args,TOKENS,offset=page["offset"],
                                             limit=page["limit"],db=db,exact_match=exact,
                                             include_attachments=True)
                union = db.execute(UNION_QUERY, dict(
                    exact=exact,owner="fixture-a",t1=TOKENS[0],t2=TOKENS[1],
                    source=bucket["source"],account=bucket["account"],
                    ids=None if bucket["ids"] is None else json.dumps(bucket["ids"]),
                    limit=page["limit"],offset=page["offset"],
                )).fetchall()
                assert [r["document_id"] for r in legacy] == page["expected"], bucket["name"]
                assert [r[0] for r in union] == page["expected"], bucket["name"]

def native_fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    for name in ("search_exact_page.sql", "search_attachment_exact.sql", "search_exact_union.sql"):
        db.executescript((FIXTURES / name).read_text())
    return db


def native_page(db, bucket, page, locator=None, owner="fixture-a"):
    sql = (ROOT / "rust/userio-read-store/src/search_combined_exact.sql").read_text()
    exact, _ = _fts_terms(TOKENS)
    return db.execute(sql, (
        owner, exact, json.dumps(TOKENS),
        bucket["source"], bucket["account"],
        None if bucket["ids"] is None else json.dumps(bucket["ids"]),
        None if locator is None else json.dumps(list(locator)),
        page["limit"], page["offset"],
    )).fetchall()


def test_native_combined_page_matches_actual_legacy_and_existing_union_fixture():
    keys = ("document_id", "conversation_id", "message_rowid", "message_id",
            "received_at", "source", "account_ref")
    with native_fixture() as db:
        db.execute("PRAGMA query_only=ON")
        exact, _ = _fts_terms(TOKENS)
        for bucket in BUCKETS:
            where, args = _message_scope(
                None, user_id="fixture-a", source=bucket["source"],
                account_ref=bucket["account"], conversation_ids=bucket["ids"] or [],
            )
            for page in bucket["pages"]:
                legacy = _exact_message_rows(
                    None, where, args, TOKENS, offset=page["offset"],
                    limit=page["limit"], db=db, exact_match=exact,
                    include_attachments=True,
                )
                actual = native_page(db, bucket, page)
                assert [row[0] for row in actual] == page["expected"], bucket["name"]
                assert [tuple(row) for row in actual] == [
                    tuple(row[k] for k in keys) for row in legacy
                ]
                assert all(len(row) == len(keys) for row in actual)


def test_native_combined_recheck_preserves_matching_arm_and_rejects_removed_identity():
    bucket = BUCKETS[0]
    page = {"limit": 200, "offset": 0}
    recheck = {"limit": 1, "offset": 0}
    with native_fixture() as db:
        candidates = {row[0]: tuple(row) for row in native_page(db, bucket, page)}
        both = candidates[101]
        attachment_only = candidates[103]
        body_only = candidates[102]
        assert [tuple(row) for row in native_page(db, bucket, recheck, both)] == [both]
        assert native_page(db, bucket, recheck, both, owner="fixture-b") == []
        db.execute("DELETE FROM message_attachments WHERE user_id=? AND source=? AND message_id=?",
                   ("fixture-a", "telegram", "m11"))
        # The document still has a matching body index, so it remains one
        # combined candidate. A later live body recheck is still mandatory.
        assert [tuple(row) for row in native_page(db, bucket, recheck, both)] == [both]
        db.execute("DELETE FROM message_attachments WHERE user_id=? AND source=? AND message_id=?",
                   ("fixture-a", "telegram", "m13"))
        assert native_page(db, bucket, recheck, attachment_only) == []
        # An orphaned stale index row does not establish a current attachment.
        db.execute("INSERT INTO attachment_search_text VALUES(?,?,?,?,?)",
                   ("fixture-a", "telegram", "m13", 0, "needle gamma"))
        assert native_page(db, bucket, recheck, attachment_only) == []
        db.execute("UPDATE messages SET deleted_at=99 WHERE rowid=12")
        assert native_page(db, bucket, recheck, body_only) == []

def test_native_combined_source_uses_same_fact_capabilities_and_store():
    source = (ROOT / "rust/userio-read-store/src/search_attachment_exact.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    fact = production.split("pub(crate) struct VerifiedAttachmentRead", 1)[1].split("}", 1)[0]
    assert "pub " not in fact and "pub(crate)" not in fact
    assert "impl VerifiedAttachmentRead" not in production
    combined = production.split("fn indexed_exact_combined_page", 1)[1].split(
        "fn attachment_matches", 1
    )[0]
    assert "IndexedArms::BodyAndAttachment" in combined
    assert "std::ptr::eq(self, candidate.store)" in combined
    assert "std::ptr::eq(fact, candidate.fact)" in combined
    shared = production.split("fn indexed_matches", 1)[1]
    assert shared.index("!fact.capabilities.read || !fact.capabilities.download") < shared.index(
        "self.connection.prepare"
    )

def test_native_combined_plan_keeps_both_fts_arms_and_indexed_identity_joins():
    # The intentionally malformed old fixture lacks the production identity
    # indexes. Mirror their key columns here (not uniqueness for malformed
    # duplicate document locators) without any production schema change.
    with native_fixture() as db:
        db.executescript("""
            CREATE UNIQUE INDEX fixture_messages_identity ON messages(user_id,source,message_id);
            CREATE INDEX fixture_document_rowid ON search_documents(message_rowid);
        """)
        db.execute("PRAGMA query_only=ON")
        sql = (ROOT / "rust/userio-read-store/src/search_combined_exact.sql").read_text()
        exact, _ = _fts_terms(TOKENS)
        plan = [r[3] for r in db.execute("EXPLAIN QUERY PLAN " + sql, (
            "fixture-a", exact, json.dumps(TOKENS), None, None, None, None, 2, 2,
        ))]
        assert sum("SCAN f VIRTUAL TABLE INDEX" in line for line in plan) == 2
        assert any("UNION" in line for line in plan)
        assert any("SEARCH m USING" in line and "fixture_messages_identity" in line for line in plan)
        assert any("SEARCH d USING" in line and "fixture_document_rowid" in line for line in plan)
        assert not any(line == "SCAN m" or line == "SCAN d" for line in plan)
