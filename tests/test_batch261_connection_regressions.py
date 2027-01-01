"""Regression coverage for connection-bound draft recovery and legacy credentials."""
import pytest

from test_oauth_connection_visibility import LocalServer, create_fixture
from test_whatsapp_delivery_reconciliation import fixture, REF, PEER, ID
from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import DeliveryUnavailableError
from universal_userio.store import SQLiteUserIOStore


CLOSED = {"ok": False, "error": "closed for this connection"}


@pytest.mark.parametrize("old_schema", [False, True])
def test_unnamed_login_authenticates_without_opening_named_token_registry(tmp_path, old_schema):
    path = tmp_path / "login.sqlite"
    store = SQLiteUserIOStore(path)
    try:
        store.seed_owner("fixture-login-owner", "synthetic-password")
        owner, login = store.login("fixture-login-owner", "synthetic-password")
        if old_schema:
            # The old store did not create the name column until named-token
            # management was first opened.
            with store._connection:
                if "name" in {r["name"] for r in store._connection.execute("PRAGMA table_info(api_tokens)")}:
                    store._connection.execute("ALTER TABLE api_tokens DROP COLUMN name")
            store.close()
            store = SQLiteUserIOStore(path)
        principal = store.authenticate_token(login)
        assert principal is not None and principal.user_id == owner.user_id
        assert not principal.delegated_credential
    finally:
        store.close()


def test_named_legacy_token_is_not_personal_login(tmp_path):
    store, service, owner, login, _, _, _ = create_fixture(tmp_path)
    try:
        named = PersonalTokens(store).create(owner.user_id, "legacy-test")
        with store._connection:
            store._connection.execute("UPDATE api_tokens SET scope=NULL WHERE id=?", (named["id"],))
        with LocalServer(service) as api:
            token = named["token"]
            # Legacy tokens retain ordinary access but never gain management authority.
            assert api.mcp(token, "userio.channels.list")["ok"]
            client, _ = store.register_oauth_client(
                redirect_uris=["https://fixture.example.invalid/callback"], token_endpoint_auth_method="none")
            grant = api.grant(store, owner, client)
            connection = api.mcp(grant["access_token"], "userio.connection.get")["connection_id"]
            path = f"/v1/oauth-connections/{connection}/hidden-chats"
            assert api.call("GET", "/v1/oauth-connections", login)[0] == 200
            assert api.call("POST", path, login, {"hidden_chats": ["hidden"]})[0] == 200
            assert api.call("GET", "/v1/oauth-connections", token)[0] == 403
            assert api.call("POST", path, token, {"hidden_chats": []})[0] == 403
            assert api.mcp(grant["access_token"], "userio.conversation.get", {"conversation_id": "hidden"}) == CLOSED
    finally:
        store.close()


def test_visible_draft_counter_read_is_chat_bound(tmp_path):
    store, service, owner, login, _, _, fake = create_fixture(tmp_path)
    try:
        tokens = PersonalTokens(store)
        token = tokens.create(owner.user_id, "fixture", hidden_chats=["hidden"])["token"]
        readonly = tokens.create(owner.user_id, "readonly", scope="read_only",
                                 hidden_chats=["hidden"])["token"]
        store.register_account(account_id="other-account", provider="gmail", display_name="Other",
                               can_read=True, can_reply=True, credential_ref="himalaya:test",
                               user_id=owner.user_id)
        foreign = tokens.create(owner.user_id, "other-account", scope="scoped_messenger",
                                grants=[{"account_ref": "other-account", "access": "read_write", "chats": None}],
                                hidden_chats=["hidden"])["token"]
        lookup = {"conversation_id": "visible", "request_id": "fixture-visible-ack-0001"}
        with LocalServer(service) as api:
            assert api.mcp(token, "userio.draft.status", lookup) == {"ok": True, "draft": {"state": "absent"}}
            visible = api.mcp(token, "userio.messages.prepare", {**lookup, "text": "visible draft"})
            hidden = api.mcp(login, "userio.messages.prepare", {
                "conversation_id": "hidden", "text": "hidden draft", "request_id": "fixture-hidden-ack-0001"})
            assert visible["ok"] and hidden["ok"]
            read = api.mcp(token, "userio.draft.status", lookup)
            assert read["draft"]["id"] == visible["draft_id"] and read["draft"]["body"] == "visible draft"
            assert api.mcp(token, "userio.draft.status", {
                "conversation_id": "visible", "draft_id": visible["draft_id"]}) == read
            for cid in ("hidden", "missing"):
                assert api.mcp(token, "userio.draft.status", {**lookup, "conversation_id": cid}) == CLOSED
            assert api.mcp(foreign, "userio.draft.status", lookup) == CLOSED
            assert not api.mcp(readonly, "userio.draft.status", lookup)["ok"]
            # A hidden draft ID paired with a visible chat is indistinguishable from an absent ID.
            wrong = api.mcp(token, "userio.draft.status", {
                "conversation_id": "visible", "draft_id": hidden["draft_id"]})
            missing = api.mcp(token, "userio.draft.status", {
                "conversation_id": "visible", "draft_id": "missing-draft"})
            assert wrong == missing == {"ok": True, "draft": {"state": "absent"}}
            assert not fake.sent
    finally:
        store.close()


@pytest.mark.parametrize("state", ["sent", "unknown"])
def test_visible_reconciliation_reads_original_attempt_only(tmp_path, state):
    service, draft_id = fixture(tmp_path, status={
        "attempt_id": "", "account_ref": REF, "chat_id": PEER,
        "state": state, "message_id": ID if state == "sent" else ""})
    store = service._store
    try:
        service.whatsapp_outbox.status["attempt_id"] = draft_id
        owner = store.default_user_id
        draft = store.draft(draft_id)
        store.register_account(account_id="other-gmail", provider="gmail", display_name="Other",
                               can_read=True, can_reply=True, credential_ref="himalaya:test", user_id=owner)
        store.ingest(InboxMessage("gmail:test", "hidden-msg", "other@example.invalid", "synthetic history", 1,
                                 peer_id="other@example.invalid"), conversation_id="hidden-other",
                     policy=ConversationPolicy("gmail-read-only"), account_ref="other-gmail", user_id=owner)
        tokens = PersonalTokens(store)
        token = tokens.create(owner, "visible", hidden_chats=["hidden-other"])["token"]
        hidden = tokens.create(owner, "hidden", hidden_chats=[draft.conversation_id])["token"]
        foreign = tokens.create(owner, "foreign", scope="scoped_messenger",
                                grants=[{"account_ref": "other-gmail", "access": "read_write", "chats": None}],
                                hidden_chats=["hidden-other"])["token"]
        readonly = tokens.create(owner, "readonly", scope="read_only", hidden_chats=["hidden-other"])["token"]
        scoped = tokens.create(owner, "scoped", scope="scoped_messenger",
                               grants=[{"account_ref": REF, "access": "read_write", "chats": None}],
                               hidden_chats=["hidden-other"])["token"]
        args = {"draft_id": draft_id, "confirm": True, "expected_text": draft.body,
                "expected_chat_id": draft.conversation_id, "expected_attachments": []}
        with LocalServer(service) as api:
            for denied in (hidden, foreign):
                assert api.mcp(denied, "userio.draft.reconcile_delivery", args) == CLOSED
            assert api.mcp(token, "userio.draft.reconcile_delivery", {
                **args, "draft_id": "missing-draft"}) == CLOSED
            assert not api.mcp(readonly, "userio.draft.reconcile_delivery", args)["ok"]
            assert not service.whatsapp_outbox.calls
            for valid in (token, scoped):
                manifest = UserIOMcpSurface(store, service, store.authenticate_token(valid)).tool_manifest()
                assert {"userio.draft.status", "userio.draft.reconcile_delivery"} <= {
                    spec["name"] for spec in manifest["tools"]}
            result = api.mcp(scoped, "userio.draft.reconcile_delivery", args)
            assert result["ok"] and result["resolution"] == ("delivered" if state == "sent" else "unknown")
            assert result["retry_allowed"] is False
            assert store.draft(draft_id).status == ("approved" if state == "sent" else "sending")
            assert not [call for call in service.whatsapp_outbox.calls if call[0] == "send"]
    finally:
        store.close()


def test_scoped_delivery_unavailable_keeps_machine_readable_outcome(tmp_path, monkeypatch):
    store, service, owner, _, _, _, fake = create_fixture(tmp_path)
    try:
        token = PersonalTokens(store).create(owner.user_id, "fixture", hidden_chats=["hidden"])["token"]
        def uncertain(*args, **kwargs):
            raise DeliveryUnavailableError("synthetic delivery outcome unknown", code="delivery_outcome_unknown")
        monkeypatch.setattr(service, "approve", uncertain)
        with LocalServer(service) as api:
            draft = api.mcp(token, "userio.messages.prepare", {
                "conversation_id": "visible", "text": "synthetic reply", "request_id": "fixture-unknown-0001"})
            assert draft["ok"], draft
            result = api.mcp(token, "userio.messages.send", {
                "draft_id": draft["draft_id"], "confirm": True, "expected_text": draft["body"],
                "expected_chat_id": draft["conversation_id"], "expected_attachments": draft["expected_attachments"]})
            assert not result["ok"] and result["code"] == "delivery_outcome_unknown"
            assert result["retry_allowed"] is False
            assert not fake.sent
    finally:
        store.close()
