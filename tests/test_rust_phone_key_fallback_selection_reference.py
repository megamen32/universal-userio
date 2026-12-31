import ast
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/store.py"


def legacy_observed(direct, canonical_account, fallback, requested, aliases=None):
    nodes = ast.walk(ast.parse(LEGACY.read_text()))
    method = next(n for n in nodes if isinstance(n, ast.FunctionDef) and n.name == "conversation_id_for_key")
    alias = next(n for n in ast.walk(ast.parse(LEGACY.read_text())) if isinstance(n, ast.FunctionDef) and n.name == "resolve_conversation_id")
    ns = {}
    exec(compile(ast.Module(body=[method, alias], type_ignores=[]), str(LEGACY), "exec"), ns)
    calls = []
    aliases = aliases or {}

    class Cursor:
        def __init__(self, value):
            self.value = value

        def fetchone(self):
            return self.value

    class FictionalObservation:
        def execute(self, sql, args):
            assert args[0] == "fictional-owner"
            if "conversation_key=?" in sql:
                assert args[1] == "phone:fictional-key-marker"
                calls.append("direct")
                return Cursor(None if direct is None else {"id": direct})
            if "SELECT canonical_id" in sql:
                calls.append("alias")
                return Cursor((aliases[args[1]],) if args[1] in aliases else None)
            if "SELECT account_ref" in sql:
                calls.append("account")
                return Cursor(None if canonical_account is None else (canonical_account,))
            assert "m.user_id=? AND m.source='phone' AND m.sender=?" in sql
            assert args[1] == "fictional-key-marker"
            assert sql.endswith(" LIMIT 1")
            if requested is None:
                assert "c.account_ref IN" not in sql
                assert len(args) == 2
            else:
                assert "c.account_ref IN ('',?)" in sql
                assert args[2] == requested
            calls.append("fallback")
            return Cursor(None if fallback is None else {"id": fallback})

    store = SimpleNamespace(_lock=nullcontext(), _connection=FictionalObservation(), _user=lambda user: user)
    store.resolve_conversation_id = lambda cid, *, user_id: ns["resolve_conversation_id"](store, cid, user_id=user_id)
    result = ns["conversation_id_for_key"](store, "phone:fictional-key-marker", user_id="fictional-owner", account_ref=requested)
    return result, calls


def test_direct_exact_or_unbound_and_one_hop():
    for account in ("fictional-account", ""):
        result, calls = legacy_observed("old", account, "historical", "fictional-account",
                                        {"old": "canonical", "canonical": "not-second-hop"})
        assert result == "canonical"
        assert calls == ["direct", "alias", "account", "alias"]


def test_mismatched_direct_or_absent_uses_first_fallback_and_account_scope():
    result, calls = legacy_observed("old", "other-account", "historical", "fictional-account",
                                    {"old": "canonical", "historical": "resolved"})
    assert result == "resolved"
    assert calls == ["direct", "alias", "account", "fallback", "alias"]
    assert legacy_observed(None, None, "historical", None) == ("historical", ["direct", "fallback", "alias"])
    assert legacy_observed(None, None, None, "fictional-account") == (None, ["direct", "fallback"])


def test_dangling_legacy_alias_is_not_positive_native_proof():
    # The historical source returns a dangling canonical id when no account
    # row exists. Native deliberately refuses an unverified target instead.
    assert legacy_observed("old", None, "historical", "fictional-account", {"old": "missing-target"}) == (
        "missing-target", ["direct", "alias", "account", "alias"])
