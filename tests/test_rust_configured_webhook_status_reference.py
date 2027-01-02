"""Exact configured webhook self-metadata legacy route and SQL, all fictional."""
import ast
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/webhook_status_read.sql"
TARGET = "/v1/webhooks/incoming"


def test_exact_legacy_owner_metadata_and_redacted_native_sql():
    from universal_userio.token_permissions import read_only_http_allowed, meeting_recorder_http_allowed
    assert not read_only_http_allowed("GET", TARGET)
    assert not meeting_recorder_http_allowed("GET", TARGET)
    http_tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    get = next(node for node in ast.walk(http_tree) if isinstance(node, ast.FunctionDef) and node.name == "do_GET")
    branch = next(node for node in ast.walk(get)
                  if isinstance(node, ast.If) and ast.unparse(node.test) == f"path == {TARGET!r}"
                  and any(isinstance(child, ast.Attribute) and child.attr == "webhook_settings"
                          for child in ast.walk(node)))
    wrapper = ast.parse("def respond(self, user_id, path):\n    pass\n").body[0]
    wrapper.body = [branch]
    store_tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    settings = next(node for node in ast.walk(store_tree)
                    if isinstance(node, ast.FunctionDef) and node.name == "webhook_settings")
    namespace = {}
    exec(compile(ast.Module(body=[settings], type_ignores=[]), "<legacy store>", "exec"), namespace)
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        db.executescript("""
        CREATE TABLE user_webhook_settings(user_id TEXT PRIMARY KEY, enabled INTEGER,
           endpoint TEXT, secret_ref TEXT, include_message_text INTEGER,
           last_attempt_at REAL, last_success_at REAL, last_error TEXT, cursor INTEGER);
        INSERT INTO user_webhook_settings VALUES
          ('fictional-owner',1,'https://fictional.invalid/own','fictional-secret-presence',
           0,10.5,9.25,'fictional error',77),
          ('fictional-other',0,'https://fictional.invalid/foreign','',1,NULL,NULL,'',88);
        """)
        db.execute("PRAGMA query_only=ON")
        store = SimpleNamespace(_user=lambda value: value, _lock=RLock(), _connection=db)
        store.webhook_settings = namespace["webhook_settings"].__get__(store)
        scope = {"service": SimpleNamespace(_store=store)}
        exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])),
                     "<legacy webhook route>", "exec"), scope)
        for owner in ("fictional-owner", "fictional-other", "fictional-missing"):
            output = []
            req = SimpleNamespace(_reply=lambda status, body, headers: output.append((status, body, headers)))
            # There is deliberately no resource-read capability observer on
            # this fake store. Legacy direct owner metadata never invokes it.
            scope["respond"](req, owner, TARGET)
            status, body, headers = output[0]
            assert status == 200 and headers == {"Cache-Control":"no-store"}
            rows = db.execute(SQL.read_text(), (owner,)).fetchall()
            if rows:
                assert len(rows) == 1
                row = rows[0]
                projected = {"configured":True,"enabled":bool(row[0]),"endpoint":row[1],
                    "include_message_text":bool(row[2]),"secret_configured":bool(row[3]),
                    "last_attempt_at":row[4],"last_success_at":row[5],"last_error":row[6]}
            else:
                projected = {"configured":False,"enabled":False,"endpoint":"",
                    "include_message_text":False,"secret_configured":False,
                    "last_attempt_at":None,"last_success_at":None,"last_error":""}
            assert body == projected
            assert "secret_ref" not in body and "cursor" not in body
            assert "fictional-secret-presence" not in str(body)


def test_configured_raw_webhook_target_uses_narrow_receipt_not_resource_grant():
    directory = ROOT / "rust/userio-read-store/src"
    classifier = (directory / "read_configured_metadata_target.rs").read_text()
    completion = (directory / "read_configured_metadata_completion.rs").read_text()
    receipt = (directory / "read_configured_metadata.rs").read_text()
    assert f'"{TARGET}" => Some(Self::IncomingWebhookStatus)' in classifier
    assert "ConfiguredMetadataTarget::IncomingWebhookStatus" in completion
    assert "ConfiguredWebhookMetadataReceipt" in completion
    assert "ConfiguredWebhookMetadataReceipt" in receipt
    projection = (ROOT / "rust/userio-read-store/src/webhook_status_read.rs").read_text()
    assert "require_verified_read(read)?" in projection
    assert "ConfiguredWebhookMetadataReceipt" in projection
    assert "owner_for(self)" in projection
