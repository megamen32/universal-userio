import ast
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
SERVICE = ROOT / "src/universal_userio/service.py"
KEYS = ROOT / "src/universal_userio/contact_keys.py"


def resolution(source, account, peer_present, primary, email_alias=None, old_phone=None):
    # Execute exactly the existing lookup statements, excluding deterministic id
    # hashing, policy, routing, ingest, listeners and all real data.
    receive = next(n for n in ast.walk(ast.parse(SERVICE.read_text()))
                   if isinstance(n, ast.FunctionDef) and n.name == "receive")
    start = next(i for i, n in enumerate(receive.body) if isinstance(n, ast.Assign)
                 and isinstance(n.value, ast.Call) and isinstance(n.value.func, ast.Attribute)
                 and n.value.func.attr == "conversation_id_for_key")
    statements = receive.body[start:start+3]
    assert isinstance(statements[1], ast.If) and isinstance(statements[2], ast.If)
    email_fn = next(n for n in ast.parse(KEYS.read_text()).body
                    if isinstance(n, ast.FunctionDef) and n.name == "is_email_source")
    calls = []

    def key_lookup(key, *, user_id, account_ref):
        assert user_id == "fictional-owner"
        if key == "primary-key-marker":
            calls.append("primary")
            assert account_ref == (account if source == "phone" and account else None)
            return primary
        assert key == "old-key-marker"
        calls.append("old-phone")
        assert account_ref == account
        return old_phone

    def contact_lookup(value, *, user_id):
        assert value == "fictional-address-marker" and user_id == "fictional-owner"
        calls.append("email")
        return email_alias

    store = SimpleNamespace(conversation_id_for_key=key_lookup, conversation_id_for_contact_address=contact_lookup)
    ns = {"self": SimpleNamespace(_store=store), "user_id": "fictional-owner",
          "message": SimpleNamespace(source=source, peer_id="peer-present-marker" if peer_present else "",
                                     sender="unused-marker", conversation_key="old-key-marker"),
          "account_ref": account, "conversation_key": "primary-key-marker",
          "mail_address": lambda _: "fictional-address-marker",
          "EMAIL_SOURCES": frozenset({"mail", "email", "gmail"})}
    exec(compile(ast.Module(body=[email_fn, *statements], type_ignores=[]), str(SERVICE), "exec"), ns)
    return ns["conversation_id"], calls


def test_primary_has_precedence():
    for source in ["gmail", "phone", "local"]:
        assert resolution(source, "fictional-account", False, "primary") == ("primary", ["primary"])


def test_email_scope_fallback_known_absent_and_normalized_family():
    for source in ["mail", "email", "gmail", "gmail:fictional", "email:fictional", " \x1cGMAIL:fictional "]:
        assert resolution(source, "fictional-account", False, None, "alias") == ("alias", ["primary", "email"])
        assert resolution(source, "fictional-account", False, None) == (None, ["primary", "email"])


def test_phone_old_key_only_exact_source_selected_account_missing_peer():
    assert resolution("phone", "fictional-account", False, None, old_phone="old-key") == ("old-key", ["primary", "old-phone"])
    assert resolution("phone", "fictional-account", False, None) == (None, ["primary", "old-phone"])
    for source, account, peer in [("phone", "", False), ("phone", "fictional-account", True),
                                 ("PHONE", "fictional-account", False), ("local", "", False)]:
        assert resolution(source, account, peer, None) == (None, ["primary"])
