"""Exact legacy workspace cursor/page versus native SQL, disposable DB only."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


@pytest.mark.parametrize("owner,after,limit,ids,head,cursor", [
    ("owner-a", 0, 2, [1,3], 9, 3),
    ("owner-a", 3, 100, [4], 9, 4),
    ("owner-a", 4, 100, [], 9, 4),
    ("owner-a", 99, 1, [], 9, 99),
    ("owner-b", 0, 100, [2], 10, 2),
    ("missing", 0, 100, [], 0, 0),
])
def test_workspace_cursor_page_parity(owner, after, limit, ids, head, cursor):
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/workspace_events_read.sql").read_text())
        db.execute("PRAGMA query_only=ON")
        old = store.workspace_events(after=after, limit=limit, user_id=owner)
        assert [x["seq"] for x in old["events"]] == ids
        assert old["cursor"] == cursor
        assert old["head"] == head
        native_head = db.execute((NATIVE / "src/workspace_events_head.sql").read_text(),
                                 (owner,)).fetchone()[0]
        rows = [dict(x) for x in db.execute((NATIVE / "src/workspace_events_page.sql").read_text(),
                                          (owner,after,limit))]
        assert {"events":rows, "cursor":rows[-1]["seq"] if rows else after,
                "head":native_head} == old
        assert db.execute("SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL").fetchone()[0] == 0
    finally:
        db.close()

def test_native_verified_workspace_event_path_uses_existing_opened_store():
    source = (NATIVE / "src/verified_raw_read.rs").read_text()
    dispatch = source.split("pub(crate) fn serve_verified_raw_read_with_context", 1)[1]
    dispatch = dispatch.split("fn verified_raw_request", 1)[0]
    gate = dispatch.index("verified_raw_request(method, raw_target, fact)")
    route = dispatch.index('if parsed.path == "/v1/workspace/events"')
    call = dispatch.index("workspace_events_read::serve_workspace_events(")
    assert gate < route < call
    assert "let Some(opened) = context else {" in dispatch[route:call]
    normalized_args = " ".join(dispatch[call:].split())
    assert "opened.store(), method, raw_target, Some(&admission)" in normalized_args
    # Reuse the standalone exact owner/read/query/cursor handler. No
    # alternate authority, connector or public route is constructed here.
    assert "VerifiedReadDecision::DirectOwner" not in dispatch
    assert "AdmittedOwner::" not in dispatch


def test_configured_raw_workspace_events_binds_exact_existing_target():
    source = (NATIVE / "src/read_configured_metadata.rs").read_text()
    target = (NATIVE / "src/read_configured_metadata_target.rs").read_text()
    completion = (NATIVE / "src/read_configured_metadata_completion.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]\nmod target;' in source
    assert "target::supported(raw_target)" in source
    dispatch = (NATIVE / "src/read_configured_metadata_owner_dispatch.rs").read_text()
    assert '"/v1/workspace/events" => Some(Self::WorkspaceEvents)' in target
    gate = target.split("fn supported", 1)[1].split("fn is_source_upload_status_path", 1)[0]
    assert "ConfiguredMetadataTarget::WorkspaceEvents" in gate
    assert "VerifiedOwnerTarget::WorkspaceEvents" in dispatch
    assert "self.finish_generic_owner_metadata(&owner,&capabilities,bound.raw_target,&bound.parsed,bound.target,wire_context,)" in "".join(completion.split())
    assert "raw_target: raw_target" in dispatch
    assert "parsed.query_pairs()" in dispatch
    assert "self.serve_verified(Some(self.bind_verified_request(fact)))" in dispatch


def test_legacy_workspace_events_get_query_refusal_and_owner_scope():
    import ast
    from types import SimpleNamespace
    from urllib.parse import parse_qs
    tree = ast.parse((NATIVE.parents[1] / "src/universal_userio/http_api.py").read_text())
    handler, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef) and node.name == "do_GET"]
    condition = ast.parse('path == "/v1/workspace/events"', mode="eval").body
    branch, = [node for node in handler.body if isinstance(node, ast.If) and ast.dump(node.test) == ast.dump(condition)]
    wrapper = ast.parse("def admitted(self, service, user_id, query):\n    pass\n").body[0]
    wrapper.body = branch.body
    scope = {}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])), "<legacy admitted workspace events>", "exec"), scope)
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    db = store._connection = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript((NATIVE / "tests/fixtures/workspace_events_read.sql").read_text())
        db.execute("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key))")
        db.execute("INSERT INTO user_preferences VALUES ('owner-a','capability:read','0',0)")
        def request(query):
            replies = []
            scope["admitted"](SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),SimpleNamespace(_store=store),"owner-a",parse_qs(query))
            assert len(replies) == 1
            return replies[0]
        assert request("owner=owner-b") == (403, {"error":"read_capability_disabled"})
        db.execute("UPDATE user_preferences SET value='1'")
        db.commit()
        db.execute("PRAGMA query_only=ON")
        for query in ("after=0&limit=2","after=&limit=2&limit=&owner="):
            status, body = request(query)
            assert status == 200 and body["schema"] == "universal.workspace-events.v1"
            assert [event["seq"] for event in body["events"]] == [1,3]
            assert body["cursor"] == 3 and body["head"] == 9
        for query in ("owner=owner-b","after=0&after=1"):
            assert request(query) == (400,{"error":"invalid workspace event query"})
        for query in ("after=-1","limit=101"):
            assert request(query) == (400,{"error":"invalid workspace event cursor or limit"})
    finally:
        db.close()


def test_native_primary_workspace_poll_exact_legacy_body_limit_and_dispatch():
    from universal_userio.mcp_surface import UserIOMcpSurface,TOOL_SPECS
    spec=next(s for s in TOOL_SPECS if s.name=="userio.workspace.poll")
    assert spec.as_dict()["inputSchema"]["properties"]=={"after":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}}
    import json,re
    normalizer=(NATIVE.parent/"userio-core/src/primary_mcp_arguments.rs").read_text()
    descriptors=json.loads(re.search(r'const EXTRA: &str = r#"(.*?)"#;',normalizer,re.S).group(1))
    assert next(d for d in descriptors if d["name"]==spec.name)==spec.as_dict()
    assert UserIOMcpSurface._workspace_event({"body":"я"*4097})=={"body":"я"*4096,"body_truncated":True}
    assert UserIOMcpSurface._workspace_event({"body":"я"*4096})=={"body":"я"*4096}
    src=(NATIVE/"src/primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.poll")' in src
    assert 'Self::WorkspacePoll => "userio.workspace.poll"' in src
    assert "workspace_events_mcp_in_snapshot(" in (NATIVE/"src/primary_mcp_read_body.rs").read_text()
    post=src.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::WorkspacePoll" in post
