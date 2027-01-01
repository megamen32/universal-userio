"""Exact synthetic legacy question-consent HMAC witness; no approval effect."""
import ast
import hashlib
import hmac
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/question_consent_binding.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    method, = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "_question_csrf"]
    # Actual legacy function, fictional inputs only. No cookie, live secret,
    # session lookup, HTTP request, approval or provider is involved.
    key = "fictional-consent-key"
    scope = {"token": key, "json": json, "hmac": hmac, "hashlib": hashlib}
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy binding>", "exec"), scope)
    session = "fictional-session-é"
    snapshot = {"action_id": "action_fixture", "action_hash": "fictional-action",
                "body_sha256": "fictional-body", "question_id": "fictional-question",
                "epoch": 7}
    cases = []
    binding = scope["_question_csrf"]
    base = binding(None, session, snapshot)
    for name, changed_session, changed_snap in [
        ("original", session, snapshot),
        ("session", "other-fictional-session", snapshot),
        ("action", session, {**snapshot, "action_id": "action_other"}),
        ("action_hash", session, {**snapshot, "action_hash": "other-action"}),
        ("body_hash", session, {**snapshot, "body_sha256": "other-body"}),
        ("question", session, {**snapshot, "question_id": "other-question"}),
        ("epoch", session, {**snapshot, "epoch": 8}),
    ]:
        cases.append({"name": name, "session": changed_session, "snapshot": changed_snap,
                      "expected": binding(None, changed_session, changed_snap),
                      "original_valid": hmac.compare_digest(base, binding(None, changed_session, changed_snap))})
    return {"key": key, "cases": cases}


def test_exact_legacy_question_binding_witness():
    assert json.loads(FIXTURE.read_text()) == reference()


if __name__ == "__main__":
    data = reference()
    FIXTURE.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")


def test_actual_legacy_consent_owner_gate():
    # Invoke only the actual legacy restriction function, with fictional
    # already-verified facts. No credential lookup or consent effects.
    from types import SimpleNamespace
    import pytest
    from universal_userio.question_coordination import AccessDenied
    tree = ast.parse((ROOT / "src/universal_userio/question_action_consent.py").read_text())
    method, = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "_owner"]
    scope = {"AccessDenied": AccessDenied}
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy owner gate>", "exec"), scope)
    store = SimpleNamespace(default_user_id="fictional-owner", capability_enabled=lambda *a, **k: True)
    consent = SimpleNamespace(store=store)
    fields = dict(user_id="fictional-owner", role="owner", service_account=False,
                  read_only=False, messenger_accounts=None, messenger_grants=None)
    scope["_owner"](consent, SimpleNamespace(**fields))
    for changes, error in [
        ({"service_account": True}, "interactive_owner_approval_required"),
        ({"read_only": True}, "interactive_owner_approval_required"),
        ({"role": "user"}, "interactive_owner_approval_required"),
        ({"user_id": "other-fictional-owner"}, "interactive_owner_approval_required"),
        ({"messenger_accounts": []}, "unrestricted_owner_session_required"),
        ({"messenger_grants": []}, "unrestricted_owner_session_required"),
    ]:
        with pytest.raises(AccessDenied, match=error):
            scope["_owner"](consent, SimpleNamespace(**{**fields, **changes}))
    store.capability_enabled = lambda *a, **k: False
    with pytest.raises(AccessDenied, match="current_send_grant_required"):
        scope["_owner"](consent, SimpleNamespace(**fields))


def test_actual_legacy_question_session_requires_interactive_owner_cookie():
    from http.cookies import SimpleCookie, CookieError
    from types import SimpleNamespace
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    method, = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "_question_owner_session"]
    principal = SimpleNamespace(service_account=False, read_only=False, role="owner", derived_session=False)
    lookup = SimpleNamespace(oauth_session_user=lambda value:
                             principal if value == "fictional-session" else None)
    scope = {"SimpleCookie": SimpleCookie, "CookieError": CookieError,
             "service": SimpleNamespace(_store=lookup)}
    exec(compile(ast.Module(body=[method], type_ignores=[]), "<legacy session gate>", "exec"), scope)
    gate = scope["_question_owner_session"]
    req = SimpleNamespace(headers={"Cookie": "userio_web_session=fictional-session"})
    assert gate(req) == (principal, "fictional-session")
    assert gate(SimpleNamespace(headers={"Authorization": "Bearer fictional"})) == (None, None)
    assert gate(SimpleNamespace(headers={"Cookie": "userio_web_session=other-fictional"})) == (None, None)
    for field, rejected in [("service_account", True), ("read_only", True), ("role", "user"), ("derived_session", True)]:
        original = getattr(principal, field)
        setattr(principal, field, rejected)
        assert gate(req) == (None, None)
        setattr(principal, field, original)
