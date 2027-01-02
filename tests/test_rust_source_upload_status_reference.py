"""Actual legacy stored upload-status projection; synthetic SQLite only."""
import ast
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import parse_qs, urlencode, urlparse

from universal_userio import http_api
from universal_userio.contracts import UserPrincipal
from universal_userio.messenger import canonical, digest
from universal_userio.messenger_uploads import MessengerUploads
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/source_upload_status.json"
OWNER = "fictional-owner"
SCOPE = {"account_ref": "telegram:fixture", "conversation_id": "fixture-chat",
         "source_message_id": "fixture-source-message"}
DATA = b"fixture file contents"


def legacy_get_branch():
    tree = ast.parse(Path(http_api.__file__).read_text())
    method = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    branch = next(n for n in ast.walk(method) if isinstance(n, ast.If)
                  and ast.unparse(n.test) == "path.startswith('/v1/conversations/') and path.endswith('/uploads')")
    fn = ast.parse("def invoke(self, path, service, principal, user_id, query):\n    pass\n")
    fn.body[0].body = [branch]
    namespace = {"__package__": "universal_userio", "unquote": __import__("urllib.parse", fromlist=["unquote"]).unquote}
    exec(compile(ast.fix_missing_locations(fn), "<actual legacy upload GET>", "exec"), namespace)
    return namespace["invoke"]


def fixture_cases():
    cases = []
    for i, name in enumerate(("staged", "bound", "expired", "consumed", "expired_or_consumed",
                              "absent", "foreign", "scope_conflict", "metadata_conflict",
                              "wrong_length", "wrong_digest", "oversized", "invalid_request_id")):
        store = SQLiteUserIOStore(":memory:")
        try:
            row = None
            request = f"fixture-upload-request-{i:02}" if name != "invalid_request_id" else "bad"
            actual_owner = "fictional-other-owner" if name == "foreign" else OWNER
            now = 1100.0 if name in {"expired", "expired_or_consumed"} else 200.0
            if name not in {"absent", "invalid_request_id"}:
                with patch("universal_userio.messenger_uploads.time.time", return_value=100.0):
                    MessengerUploads(store, actual_owner).stage_bytes(
                        {**SCOPE, "source_hash": "fixture-source-hash",
                         "source_binding": {"edited_at": 0, "peer_id": "fixture-peer"}, "thread_id": ""},
                        filename="тест.txt", mime_type="text/plain", data=DATA,
                        sha256=hashlib.sha256(DATA).hexdigest(), request_id=request)
                row = dict(store._connection.execute("SELECT * FROM messenger_uploads WHERE user_id=? AND request_id=?",
                                                     (actual_owner, request)).fetchone())
                if name in {"consumed", "expired_or_consumed"}: row["data"] = None
                if name == "bound": row["action_id"] = "fixture-action"
                if name == "scope_conflict":
                    binding = json.loads(row["binding"])
                    binding["source_message_id"] = "different-source"
                    row["binding"] = canonical(binding).decode()
                    row["hash"] = digest({"binding": binding, "metadata": json.loads(row["metadata"])})
                if name == "metadata_conflict": row["hash"] = "0"*64
                if name == "oversized":
                    metadata = json.loads(row["metadata"])
                    metadata["size"] = 1_000_000_001
                    row["metadata"] = canonical(metadata).decode()
                    row["hash"] = digest({"binding": json.loads(row["binding"]), "metadata": metadata})
                if name == "wrong_length": row["data"] = b"short"
                if name == "wrong_digest": row["data"] = b"x"*len(DATA)
                store._connection.execute("UPDATE messenger_uploads SET binding=?,metadata=?,hash=?,data=?,action_id=? WHERE user_id=? AND request_id=?",
                                          (row["binding"], row["metadata"], row["hash"], row["data"], row["action_id"], actual_owner, request))
            with patch("universal_userio.messenger_uploads.time.time", return_value=now):
                try:
                    expected = {"status": 200, "body": MessengerUploads.status_for(store, OWNER, SCOPE, request)}
                except ValueError as error:
                    expected = {"status": 409, "body": {"error": str(error)}}
            if row:
                # The only data in this fixture is a tiny invented text.
                row["data"] = row["data"].decode() if row["data"] is not None else None
            cases.append({"name": name, "request_id": request, "now": now, "scope": SCOPE,
                          "row": row, "expected": expected})
        finally:
            store.close()
    return cases


def test_actual_legacy_upload_status_fixture_and_http_boundary():
    cases = fixture_cases()
    assert cases == json.loads(FIXTURE.read_text())
    invoke = legacy_get_branch()
    for case in cases:
        store = SQLiteUserIOStore(":memory:")
        try:
            store._connection.execute("INSERT INTO provider_accounts VALUES(?,?,?,?,?,?,?,?)",
                                      (OWNER,SCOPE["account_ref"],"telegram","Fixture",1,1,"fixture-reference",1))
            store._connection.execute("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES(?,?,?,?,?,?,?,?,?)",
                                      (OWNER,SCOPE["conversation_id"],"fixture-key","fixture-route","telegram","fixture-sender",1,SCOPE["account_ref"],"fixture-peer"))
            if case["row"]:
                row = dict(case["row"])
                if row["data"] is not None:
                    row["data"] = row["data"].encode()
                MessengerUploads(store, row["user_id"])
                store._connection.execute("INSERT INTO messenger_uploads VALUES(?,?,?,?,?,?,?,?,?)",
                                          tuple(row[k] for k in ("user_id","id","request_id","binding","metadata","hash","data","expires_at","action_id")))
            store._connection.commit()
            principal = UserPrincipal(OWNER,"fixture-owner","owner")
            target = "/v1/conversations/fixture-chat/uploads?" + urlencode(
                {"request_id": case["request_id"], "source_message_id": SCOPE["source_message_id"]})
            parsed = urlparse(target)
            outputs = []
            handler = SimpleNamespace(_reply=lambda status,body,*headers: outputs.append({"status":status,"body":body}))
            before = store._connection.total_changes
            with patch("universal_userio.messenger_uploads.time.time", return_value=case["now"]):
                invoke(handler, parsed.path, SimpleNamespace(_store=store), principal, OWNER, parse_qs(parsed.query))
            assert outputs == [case["expected"]], case["name"]
            assert store._connection.total_changes == before
        finally:
            store.close()


if __name__ == "__main__":
    FIXTURE.write_text(json.dumps(fixture_cases(), ensure_ascii=False, indent=2)+"\n")
