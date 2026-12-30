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
