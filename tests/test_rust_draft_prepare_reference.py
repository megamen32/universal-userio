"""Existing HTTP and ContactStarter.prepare with fictional no-write recordings."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
import pytest
from universal_userio.contact_start import ContactStarter
from universal_userio.contracts import ReplyDraft
from universal_userio.draft_status import manual_draft_id

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/draft_prepare_reference.json"
OWNER = "fictional-owner"
BODY = dict(conversation_id="alias", text="  fictional text \n", request_id="fictional-request")


class Store:
    enabled = True
    capability = True
    def resolve_conversation_id(self, raw, *, user_id):
        assert raw == "alias" and user_id == OWNER
        return "fixture-chat"
    def conversation(self, canonical, *, user_id):
        assert canonical == "fixture-chat" and user_id == OWNER
        return dict(id=canonical, account_ref="fixture-account", source="fixture")
    def accounts(self, *, user_id):
        assert user_id == OWNER
        return [dict(id="fixture-account", enabled=self.enabled, capabilities=["reply"])]
    def draft_attachment_snapshot(self, draft, *, user_id):
        assert user_id == OWNER and draft == manual_draft_id(OWNER, BODY["request_id"])
        return []
    def _table_exists(self, name):
        assert name == "draft_formatting"
        return False
    def capability_enabled(self, capability, *, user_id):
        assert capability == "send" and user_id == OWNER
        return self.capability


def run(body, *, enabled=True, capability=True):
    store = Store()
    store.enabled = enabled
    store.capability = capability
    calls = []
    def prepare_manual(conversation, **kw):
        assert conversation == "fixture-chat"
        assert kw == dict(body="fictional text", request_id=BODY["request_id"],
                          user_id=OWNER, notify=False, reply_to=None, media=None)
        calls.append(kw)
        return ReplyDraft(manual_draft_id(OWNER, kw["request_id"]), conversation, kw["body"], "proposed")
    service = SimpleNamespace(_store=store)
    service.contact_starter = ContactStarter(store, SimpleNamespace(prepare_manual_message=prepare_manual))
    replies = []
    handler = SimpleNamespace(_json=lambda: body, _reply=lambda *args: replies.append(args))
    tree = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    branch, = [node for node in ast.walk(tree) if isinstance(node, ast.If)
               and ast.unparse(node.test) == "path == '/v1/messages/prepare'"]
    wrapper = ast.FunctionDef(name="route", args=ast.arguments(posonlyargs=[], args=[], kwonlyargs=[],
        kw_defaults=[], defaults=[]), body=[branch], decorator_list=[])
    scope = dict(path="/v1/messages/prepare", service=service, user_id=OWNER,
                 self=handler, principal=SimpleNamespace(messenger_grants=None))
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper], type_ignores=[])), "<legacy route>", "exec"), scope)
    try:
        scope["route"]()
    except ValueError as exc:
        # Existing outer do_POST catches KeyError/ValueError as 400.
        replies.append((400, {"error": str(exc)}))
    return replies, calls


def test_actual_prepare_response_has_exact_legacy_fields_without_delivery():
    response, calls = run(BODY)
    assert len(calls) == 1
    assert response == [(202, json.loads(FIXTURE.read_text()))]


@pytest.mark.parametrize("body,enabled,capability,error", [
    ({**BODY, "unknown": True}, True, True, "unknown_prepare_field"),
    ({**BODY, "text": " \x1c "}, True, True, "contact_message_required"),
    ({**BODY, "request_id": "short"}, True, True, "request_id_required"),
    ({**BODY, "identifier": "another"}, True, True, "provide_conversation_id_or_account_and_identifier"),
    ({**BODY, "account_ref": "different"}, True, True, "contact_account_conflict"),
    (BODY, False, True, "contact_account_disabled"),
    ({**BODY, "unknown": True}, True, False, "send_capability_disabled"),
])
def test_actual_order_and_refusal(body, enabled, capability, error):
    response, calls = run(body, enabled=enabled, capability=capability)
    assert not calls
    assert response == [(400 if capability else 403, {"error": error})]
