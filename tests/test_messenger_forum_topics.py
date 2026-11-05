"""Forum reads and creates stay within the existing account, chat and ledger."""
import hashlib
import pytest
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = "telegram:900001101"
PEER = "-100900001700"

class TopicOutbox:
    def __init__(self):
        self.reads, self.prepares, self.calls = [], [], []
        self.submissions = set()
        self.unknown = False
        self.wrong_identity = False

    def telegram_forum_topics(self, **args):
        self.reads.append(args)
        return {"ok": True, "account_id": ACCOUNT if not self.wrong_identity else "telegram:900009999",
                "peer_id": args["peer_id"], "forum": True,
                "topics": [{"topic_id": "12", "thread_id": "12", "title": "Planning"}],
                "total_count": 1, "next_offset": None, "can_create_topic": True}

    def telegram_admin_prepare(self, **args):
        self.prepares.append(args)
        return {"ok": True, "account_id": args["account_ref"], "operation": args["operation"],
                "resolved": {"actor_id": ACCOUNT.split(":")[1], "title": args["payload"]["title"]}}

    def telegram_admin_execute(self, **args):
        self.calls.append(args)
        self.submissions.add(args["request_id"])
        if self.unknown:
            return {"ok": True, "account_id": ACCOUNT, "operation": args["operation"],
                    "peer_id": PEER, "status": "unknown", "receipt": "fixture-receipt"}
        return {"ok": True, "account_id": ACCOUNT if not self.wrong_identity else "telegram:900009999",
                "operation": args["operation"], "peer_id": PEER, "status": "complete",
                "receipt": "fixture-receipt", "topic_id": "19", "thread_id": "19", "verified": True,
                "title": args["payload"]["title"], "conversation_kind": "channel"}

@pytest.fixture(params=["channel", "group"])
def setup(tmp_path, request):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    outbox = TopicOutbox()
    service = UserIOService(store, object(), object(), telegram_outbox=outbox)
    store.register_account(account_id=ACCOUNT, provider="telegram", display_name="Forum fixture",
                           can_read=True, can_reply=True, credential_ref="telegram-qr:forum-fixture")
    cid, _ = service.receive(InboxMessage(source="telegram", message_id=f"{ACCOUNT}|{PEER}:7",
        sender="900001202", body="fixture", received_at=100, direction="incoming", peer_id=PEER,
        conversation_kind=request.param), route_id="telegram", account_ref=ACCOUNT)
    return store, outbox, UserIOMcpSurface(store, service), cid

def args(cid, **extra):
    return {"account_ref": ACCOUNT, "conversation_id": cid, **extra}

def create_args(cid, **extra):
    return args(cid, title="  Exact topic  ", request_id="forum-topic-request-001", **extra)

def test_full_access_create_verified_and_deduplicated(setup):
    store, outbox, api, cid = setup
    request = create_args(cid)
    result = api.dispatch("userio.messenger.forum_topics.create", request, principal=store.owner())
    assert result["ok"], result
    action = result["action"]
    assert action["status"] == "accepted"
    assert action["receipt"]["result"] == {"title": "  Exact topic  ", "conversation_kind": "channel",
                                           "topic_id": "19", "thread_id": "19", "verified": True}
    again = api.dispatch("userio.messenger.forum_topics.create", request, principal=store.owner())
    assert again["action"] == action
    assert len(outbox.calls) == len(outbox.prepares) == 1
    conflict = api.dispatch("userio.messenger.forum_topics.create", {**request, "title": "Different"},
                           principal=store.owner())
    assert conflict["error"] == "idempotency_conflict"
    assert len(outbox.calls) == 1

@pytest.mark.parametrize("title", ["", " ", "x" * 129, "Ж" * 65, "bad\nname", 12, None])
def test_invalid_titles_never_reach_provider(setup, title):
    store, outbox, api, cid = setup
    result = api.dispatch("userio.messenger.forum_topics.create", {**create_args(cid), "title": title},
                          principal=store.owner())
    assert not result["ok"]
    assert not outbox.prepares and not outbox.calls

@pytest.mark.parametrize("extra", [{"account_ref": "telegram:alias"}, {"conversation_id": "missing"},
                                  {"request_id": "short"}])
def test_invalid_ids_never_create(setup, extra):
    store, outbox, api, cid = setup
    assert not api.dispatch("userio.messenger.forum_topics.create", {**create_args(cid), **extra},
                            principal=store.owner())["ok"]
    assert not outbox.calls

def test_unknown_preserves_action_and_provider_request_identity(setup):
    store, outbox, api, cid = setup
    outbox.unknown = True
    request = create_args(cid)
    first = api.dispatch("userio.messenger.forum_topics.create", request, principal=store.owner())
    assert not first["ok"]
    action_id = "action_" + hashlib.sha256((store.default_user_id + "\0" + request["request_id"]).encode()).hexdigest()
    read = api.dispatch("userio.messenger.get", {"action_id": action_id}, principal=store.owner())
    assert read["action"]["status"] == "sending"
    second = api.dispatch("userio.messenger.forum_topics.create", request, principal=store.owner())
    assert not second["ok"]
    assert {c["request_id"] for c in outbox.calls} == {action_id}
    assert len(outbox.submissions) == 1 and len(outbox.prepares) == 1

def test_listing_identity_and_offset_validation(setup):
    store, outbox, api, cid = setup
    offset = {"offset_date": 123, "offset_id": 19, "offset_topic": 12}
    result = api.dispatch("userio.messenger.forum_topics.list", args(cid, limit=7, offset=offset),
                          principal=store.owner())
    assert result["ok"] and result["topics"][0]["title"] == "Planning"
    assert outbox.reads == [{"account_ref": ACCOUNT, "peer_id": PEER, "limit": 7, "offset": offset}]
    for invalid in ({"limit": 0}, {"limit": True}, {"offset": {"offset_topic": -1}},
                    {"offset": {"offset_date": True}}, {"offset": {"peer_id": "foreign"}}):
        assert not api.dispatch("userio.messenger.forum_topics.list", args(cid, **invalid),
                                principal=store.owner())["ok"]
    assert len(outbox.reads) == 1
    outbox.wrong_identity = True
    wrong = api.dispatch("userio.messenger.forum_topics.list", args(cid), principal=store.owner())
    assert wrong["error"] == "forum_topics_identity_conflict"

@pytest.mark.parametrize("access", ["read_only", "read_write"])
def test_scoped_principal_lists_only_its_chat_and_cannot_create(setup, access):
    store, outbox, api, cid = setup
    token = PersonalTokens(store).create(store.default_user_id, "forum fixture", scope="scoped_messenger",
        grants=[{"account_ref": ACCOUNT, "access": access, "telegram_admin": True,
                 "chats": [{"conversation_id": cid, "access": access}]}])
    principal = store.authenticate_token(token["token"])
    assert api.dispatch("userio.messenger.forum_topics.list", args(cid), principal=principal)["ok"]
    outside = api.dispatch("userio.messenger.forum_topics.list", args("foreign"), principal=principal)
    assert outside["error"] == "chat_or_account_outside_token_scope"
    denied = api.dispatch("userio.messenger.forum_topics.create", create_args(cid), principal=principal)
    assert not denied["ok"] and not outbox.calls
    manifest = {tool["name"] for tool in api.tool_manifest(principal=principal)["tools"]}
    assert "userio.messenger.forum_topics.list" in manifest
    assert "userio.messenger.forum_topics.create" not in manifest
    assert len(outbox.reads) == 1

def test_read_only_principal_lists_but_cannot_create(setup):
    store, outbox, api, cid = setup
    token = PersonalTokens(store).create(store.default_user_id, "read fixture", scope="read_only")
    principal = store.authenticate_token(token["token"])
    assert api.dispatch("userio.messenger.forum_topics.list", args(cid), principal=principal)["ok"]
    denied = api.dispatch("userio.messenger.forum_topics.create", create_args(cid), principal=principal)
    assert denied["error"] == "read_only_token" and not outbox.calls

def test_wrong_create_account_receipt_stays_unknown(setup):
    store, outbox, api, cid = setup
    outbox.wrong_identity = True
    result = api.dispatch("userio.messenger.forum_topics.create", create_args(cid), principal=store.owner())
    assert not result["ok"] and len(outbox.calls) == 1


def test_provider_listing_failure_is_read_failure_without_action(setup):
    store, outbox, api, cid = setup
    def unavailable(**_args):
        raise TimeoutError("provider unavailable")
    outbox.telegram_forum_topics = unavailable
    result = api.dispatch("userio.messenger.forum_topics.list", args(cid), principal=store.owner())
    assert result["error"] == "forum_topics_provider_unavailable"
    assert not outbox.calls and not outbox.prepares

def test_scoped_approval_cannot_bypass_topic_create_restriction(setup):
    store, outbox, api, cid = setup
    outbox.unknown = True
    api.dispatch("userio.messenger.forum_topics.create", create_args(cid), principal=store.owner())
    with store._lock:
        row = store._connection.execute("SELECT id,hash FROM messenger_actions").fetchone()
    token = PersonalTokens(store).create(store.default_user_id, "admin fixture", scope="scoped_messenger",
        grants=[{"account_ref": ACCOUNT, "access": "read_write", "telegram_admin": True, "chats": None}])
    result = api.dispatch("userio.messenger.approve",
        {"action_id": row["id"], "expected_hash": row["hash"], "confirm": True},
        principal=store.authenticate_token(token["token"]))
    assert result["error"] == "forum_topic_create_requires_full_access"
    assert len(outbox.calls) == 1


def test_http_outbox_uses_existing_account_scoped_connector_endpoint():
    import io
    import json
    from connector_probe import reachable_probe
    from universal_userio.adapters import TelegramQrHttpOutbox
    captured = []
    def run(request, **_kwargs):
        captured.append(request)
        return io.BytesIO(json.dumps({"ok": True, "account_id": ACCOUNT, "peer_id": PEER,
            "forum": True, "topics": [], "next_offset": None}).encode())
    outbox = TelegramQrHttpOutbox("http://127.0.0.1:18095/", "fixture-token", runner=run, probe=reachable_probe)
    result = outbox.telegram_forum_topics(account_ref=ACCOUNT, peer_id=PEER, limit=5,
        offset={"offset_topic": 19})
    assert result["topics"] == []
    assert captured[0].full_url == "http://127.0.0.1:18095/forum/topics"
    assert json.loads(captured[0].data) == {"account_id": ACCOUNT, "peer_id": PEER, "limit": 5,
                                          "offset": {"offset_topic": 19}}

def test_relay_wrapper_forwards_forum_reads_and_create_preflight(setup, tmp_path):
    from universal_userio.relay_account_bridge import RelayAccountBridge
    store, outbox, _api, _cid = setup
    token = tmp_path / "relay-token"
    token.write_text("fixture-token")
    bridge = RelayAccountBridge(fallback=outbox, store=store, base_url="http://relay.invalid",
        token_file=str(token), approval_key="fixture-key", account_id=ACCOUNT,
        peer_id="900001301", guard_file=str(tmp_path / "guard"))
    assert bridge.telegram_forum_topics(account_ref=ACCOUNT, peer_id=PEER)["topics"]
    assert bridge.telegram_admin_prepare(account_ref=ACCOUNT, operation="forum_topic_create",
        payload={"peer_id": PEER, "title": "Fixture"})["ok"]
    assert len(outbox.reads) == len(outbox.prepares) == 1
