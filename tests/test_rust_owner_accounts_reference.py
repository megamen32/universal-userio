"""Exact existing GET accounts projection on shared fictional store rows."""
import ast
import json
import re
import sqlite3
import threading
from pathlib import Path
from types import SimpleNamespace
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def reference(caps, read_only=False, extra_sql=""):
    """Run unchanged Python route body and store methods, no runtime or credentials."""
    store_source = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in store_source.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    functions = [node for node in cls.body if isinstance(node, ast.FunctionDef)
                 and node.name in {"accounts", "latest_message_at"}]
    env = {}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<synthetic store methods>", "exec"), env)
    store = SimpleNamespace(_connection=sqlite3.connect(":memory:"), _lock=threading.RLock())
    store._connection.row_factory = sqlite3.Row
    store._user = lambda owner: owner
    store.accounts = lambda **kwargs: env["accounts"](store, **kwargs)
    store.latest_message_at = lambda *args, **kwargs: env["latest_message_at"](store, *args, **kwargs)
    store.user_capabilities = lambda *, user_id: caps
    store._connection.executescript((FIXTURES / "owner_accounts.sql").read_text() + extra_sql)
    try:
        tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
        helpers = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                   and node.name in {"_public_account_source", "_account_disconnect_reason"}]
        blocks = [node for node in ast.walk(tree) if isinstance(node, ast.If)
                  and ast.unparse(node.test) == "path == '/v1/accounts'"
                  and any(isinstance(n, ast.Attribute) and n.attr == "latest_message_at"
                          for stmt in node.body for n in ast.walk(stmt))]
        assert len(blocks) == 1
        route = ast.parse("def version(self, service, user_id, principal):\n    pass\n").body[0]
        route.body = blocks[0].body
        http = {"Mapping": Mapping, "re": re}
        exec(compile(ast.fix_missing_locations(ast.Module(body=[*helpers, route], type_ignores=[])),
                     "<synthetic account handler>", "exec"), http)
        replies = []
        http["version"](SimpleNamespace(_reply=lambda status, body: replies.append((status, body))),
                        SimpleNamespace(_store=store), "fixture-a", SimpleNamespace(read_only=read_only))
        assert len(replies) == 1 and replies[0][0] == 200
        return replies[0][1]
    finally:
        store._connection.close()


def test_native_owner_accounts_reference():
    cases = json.loads((FIXTURES / "owner_accounts.json").read_text())
    for case in cases:
        assert reference(case["caps"], case["read_only"]) == case["body"]


if __name__ == "__main__":
    test_native_owner_accounts_reference()
    print("account reference PASS")


def test_configured_raw_accounts_use_existing_mask_and_concrete_public_effect():
    source=(ROOT / "rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    completion=(ROOT / "rust/userio-read-store/src/read_configured_metadata_completion.rs").read_text()
    dispatch=(ROOT / "rust/userio-read-store/src/read_configured_metadata_owner_dispatch.rs").read_text()
    target=(ROOT / "rust/userio-read-store/src/read_configured_metadata_target.rs").read_text()
    assert '#[path = "read_configured_metadata_target.rs"]' in source and "mod target;" in source
    assert '"/v1/accounts" => Some(Self::Accounts)' in target
    assert 'Some(Self::Accounts)' in target.split('raw_target.starts_with("/v1/accounts?")',1)[1].split("\n",1)[0]
    gate=source.split("fn configured_metadata_target_supported",1)[1].split("#[derive",1)[0]
    assert "target::supported(raw_target)" in gate
    supported=target.split("fn supported",1)[1]
    assert "ConfiguredMetadataTarget::Accounts" in supported
    assert "Self::Accounts => Some(VerifiedOwnerTarget::Accounts { query })" in target
    verify=source.split("fn verify_private_configured_metadata",1)[1]
    assert "ConfiguredMetadataTarget::from_raw(raw_target)" in verify
    assert "target.matches_raw(raw_target, &parsed)" in verify
    assert "self.finish_generic_owner_metadata(&owner,&capabilities,bound.raw_target,&bound.parsed,bound.target,wire_context,)" in "".join(completion.split())
    assert "parsed.query_pairs()" in dispatch
    assert "read: capabilities.read" in dispatch and "send: capabilities.send" in dispatch
    concrete=(ROOT / "rust/userio-read-store/src/concrete_owner_read_service.rs").read_text()
    assert '"/v1/accounts"' in concrete and "PublicAccountReadEffects" in concrete


def test_legacy_binding_independent_phone_account_and_capability_mask():
    # Same ordinary owner GET body as the native raw fixture, with a foreign
    # same-ID collision and a binding-dependent foreign account. The selected
    # phone class never depends on which fictional reference is stored.
    extra = """
      DELETE FROM provider_accounts WHERE user_id='fixture-a';
      INSERT INTO provider_accounts VALUES
      ('fixture-a','phone:sip:fixture','phone','Fixture phone',1,1,'fictional-reference',1),
      ('fixture-b','phone:sip:fixture','phone','Foreign phone',1,1,'foreign-reference',1),
      ('fixture-b','foreign-dependent','gmail','Foreign dependent',1,1,'foreign-reference',1);
      INSERT INTO conversations VALUES ('fixture-a','same','phone:sip:fixture'),('fixture-b','same','phone:sip:fixture');
      INSERT INTO messages VALUES ('fixture-a','same','phone',12.5,NULL),('fixture-b','same','phone',999,NULL);
    """
    expected={"id":"phone:sip:fixture","provider":"phone","display_name":"Fixture phone","capabilities":[],"enabled":True,"source":"phone","last_message_at":12.5,"can_disconnect":True,"disconnect_reason":""}
    for enabled in (False,True):
        expected["capabilities"]=["read","reply"] if enabled else []
        assert reference({"read":enabled,"send":enabled,"download":True}, extra_sql=extra)=={"accounts":[expected]}
