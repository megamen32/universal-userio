
"""Exact legacy admission reference from source only: fictional values."""
import ast
import hashlib
import hmac
from pathlib import Path
import re
from types import SimpleNamespace
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parents[1]

def function(path, name, globals_):
    original = ast.parse((ROOT / path).read_text())
    fn = next(node for node in ast.walk(original)
              if isinstance(node, ast.FunctionDef) and node.name == name)
    body = ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[]))
    exec(compile(body, str(path), "exec"), globals_)
    return globals_[name]

def test_absent_origin_is_an_exact_independent_legacy_branch():
    check = function("src/universal_userio/http_api.py", "_mcp_origin_allowed", {"urlparse": urlparse})
    class Host:
        def __init__(self, headers):
            self.headers = headers
        def _base_url(self):
            raise AssertionError("absent Origin must return before using any base")
    assert check(Host({}))
    assert check(Host({"Origin": ""}))
    # The native subset refuses present Origin rather than trusting Host.
    try:
        check(Host({"Origin":"https://unverified.invalid"}))
    except AssertionError:
        pass
    else:
        raise AssertionError("present origin must check the base")

def test_link_bearer_lexical_negative_proves_no_dynamic_inbound_match():
    touched = []
    def link_token(*_):
        touched.append("token")
        raise AssertionError("non-link syntax must not invoke link digest")
    def account(*_):
        touched.append("account")
        raise AssertionError("non-link syntax must not invoke DB")
    check = function("src/universal_userio/account_links.py", "inbound",
        {"os":SimpleNamespace(environ={"USERIO_LINK_SECRET":"fictional"}), "re":re, "hmac":hmac,
         "link_token":link_token, "_account_of":account})
    for bearer in ["Bearer fixture-primary-full", "Bearer  " + "a"*32+"."+"b"*64,
                   "Bearer " + "A"*32+"."+"b"*64, "Bearer " + "a"*31+"."+"b"*64,
                   "Bearer " + "a"*32+"."+"b"*64+" "]:
        assert check(None, bearer) == []
    assert not touched
    try:
        check(None, "Bearer "+"a"*32+"."+"b"*64)
    except AssertionError:
        pass
    else:
        raise AssertionError("exact dynamic link shape cannot be excluded without proof")
    assert touched == ["token"]

def test_native_exact_binary_owner_sql_does_not_inherit_column_collation():
    import sqlite3
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE workspace_triage_settings(user_id TEXT COLLATE NOCASE,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL)")
    db.executemany("INSERT INTO workspace_triage_settings VALUES(?,?,?,?,?,?)",
        [("A",1,0.9,0.9,99,10),("a",0,0.2,0.9,7,11)])
    sql = (ROOT / "rust/userio-read-store/src/workspace_triage_settings_read.sql").read_text()
    assert [row[3] for row in db.execute(sql, ("a",))] == [7]
    assert [row[3] for row in db.execute(sql, ("A",))] == [99]

def test_primary_source_uses_pending_socket_in_explicit_feature_listener_only():
    source = (ROOT / "rust/userio-read-store/src/primary_mcp_admission.rs").read_text()
    bridge = (ROOT / "rust/userio-read-store/src/native_raw_configured_transport.rs").read_text()
    dispatch = (ROOT / "rust/userio-read-store/src/native_raw_configured_dispatch.rs").read_text()
    listener = (ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    # Existing real receive, two ordered principal resolutions, body then
    # verified same-store snapshot/normalized fixed tool read; no base or proxy.
    assert "pending: PendingPrimaryMcp" in source
    assert "receive_primary_mcp_head(stream)" not in source
    assert source.count("ProxyRouteEligibility::Denied") == 2
    assert "ProxyRouteEligibility::Allowed" not in source
    assert "observe_frame_without_origin" in source
    body = (ROOT / "rust/userio-read-store/src/primary_mcp_read_body.rs").read_text()
    assert "owner_workspace_triage_settings_in_snapshot" in body
    assert "serve_private_primary_mcp_pending(policy, pending)" in dispatch
    assert "receive_dispatch_raw(stream)" in bridge
    assert listener.count("runtime.receive_dispatch_request(&mut stream)") == 1
    assert "serve_dispatch_received(request)" in listener
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    assert 'feature = "configured-metadata-transport"' in main
    assert '"--configured-metadata"' in main
    assert "runtime.route(request.method().as_str(), request.url())" in main
    assert "receive_dispatch_request" not in main
