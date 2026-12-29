"""Offline verified-principal and native journal adapter tests, without sends."""
import json
from pathlib import Path

import pytest

from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.question_coordination import AccessDenied, Busy, Rejected
from universal_userio.question_runtime import QuestionRuntime
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class NoGenerator:
    def generate(self, *_args, **_kwargs):
        raise AssertionError("no generation in journal test")


class NoOutbox:
    def send_reply(self, **_kwargs):
        raise AssertionError("no network send permitted")


@pytest.fixture()
def context(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "native-store.sqlite3")
    store.register_account(
        account_id="telegram:123456789", provider="telegram",
        display_name="Synthetic Dot", can_read=True, can_reply=True,
        credential_ref="telegram-qr:synthetic",
    )
    service = UserIOService(store, NoGenerator(), NoOutbox())
    cid, accepted = service.receive(
        InboxMessage(
            "telegram", "fixture-provider-id", "owner-fixture",
            "Human question", 1.0, conversation_kind="direct",
            peer_id="12345", sender_is_bot=False,
        ), route_id="telegram", account_ref="telegram:123456789",
    )
    assert accepted is True
    event = store.workspace_events()["events"][0]
    seq = int(event["seq"])
    persisted_source_id = str(event["message_id"])
    binding = tmp_path / "dot-binding.json"
    binding.write_text(json.dumps({
        "enabled": True, "owner": "12345",
        "room": "verified-room-1", "botAccountId": "telegram:123456789",
    }))
    binding.chmod(0o600)
    runtime = QuestionRuntime(
        store, key=b"test-existing-userio-lease-key-longer-32bytes",
        dot_binding_path=binding,
    )
    owner = store.owner()
    dot = UserPrincipal(owner.user_id, owner.username, owner.role, service_account=True)
    manager = UserPrincipal(
        owner.user_id, owner.username, owner.role,
        messenger_accounts=("telegram:123456789",),
    )
    with store._lock, store._connection:
        store._connection.execute("""
            CREATE TABLE messenger_actions (
                user_id TEXT NOT NULL, id TEXT NOT NULL,
                request_id TEXT NOT NULL, envelope TEXT NOT NULL,
                hash TEXT NOT NULL, status TEXT NOT NULL, created_at REAL NOT NULL,
                receipt TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(user_id,id), UNIQUE(user_id,request_id)
            )
        """)
        env = {
            "user_id": owner.user_id, "account_ref": "telegram:123456789",
            "conversation_id": cid, "source_message_id": persisted_source_id,
            "source_hash": "verified-immutable-source", "action": "reply",
            "action_id": "action_fixture", "request_id": "outgoing-fixture-id-123456",
            "payload": {"text": "Synthetic result"},
        }
        store._connection.execute(
            "INSERT INTO messenger_actions VALUES (?,?,?,?,?,'proposed',1.0,'')",
            (owner.user_id, "action_fixture", "outgoing-fixture-id-123456",
             json.dumps(env), "snapshot-hash"),
        )
    yield runtime, store, seq, dot, manager, cid, binding
    store.close()


def test_verified_actor_scope_and_message_level_handoff(context):
    runtime, store, seq, dot, manager, cid, binding = context
    first = runtime.dispatch(dot, "acquire", {
        "event_seq": seq, "revision": "0", "request_id": "dot-acquire-1",
    })
    assert first["holder"] == "dot"
    with pytest.raises(Busy):
        runtime.dispatch(manager, "acquire", {
            "event_seq": seq, "revision": "0", "request_id": "mgr-loses-1",
        })
    assert runtime.dispatch(dot, "pause", {
        "event_seq": seq, "revision": "0", "request_id": "pause-one-1",
    })["state"] == "paused"
    assert runtime.dispatch(dot, "handoff", {
        "event_seq": seq, "revision": "0", "request_id": "handoff-mgr-1",
        "target_holder": "manager",
    })["holder"] == "manager"
    resumed = runtime.dispatch(manager, "resume", {
        "event_seq": seq, "revision": "0", "request_id": "resume-one-1",
    })
    assert resumed["holder"] == "manager"
    with pytest.raises((Rejected, AccessDenied)):
        runtime.dispatch(dot, "renew", {
            "event_seq": seq, "revision": "0", "request_id": "old-renew-1",
            "epoch": first["epoch"], "lease_token": first["lease_token"],
        })
    assert runtime.dispatch(manager, "audit", {"event_seq": seq})[-1]["action"] == "rejected"


def test_saved_messenger_action_is_only_original_outgoing_journal(context):
    runtime, store, seq, dot, manager, cid, binding = context
    lease = runtime.dispatch(manager, "acquire", {
        "event_seq": seq, "revision": "0", "request_id": "manager-acquire-1",
    })
    result = runtime.dispatch(manager, "result_saved", {
        "event_seq": seq, "revision": "0",
        "epoch": lease["epoch"], "lease_token": lease["lease_token"],
        "request_id": "result-stored-1",
        "result_ref": "messenger:action_fixture",
    })
    assert result["result_ref"] == "messenger:action_fixture"
    # Only trusted adapter, not public RPC, can reserve outgoing.
    with pytest.raises(Rejected):
        runtime.dispatch(manager, "reserve_delivery", {"event_seq": seq})
    runtime.coordinator.reserve_delivery(
        manager, seq, "0", lease["lease_token"], lease["epoch"],
        "outgoing-fixture-id-123456",
    )
    with store._lock, store._connection:
        store._connection.execute(
            "UPDATE messenger_actions SET status='sending' WHERE id='action_fixture'",
        )
    assert runtime.dispatch(manager, "reconcile", {
        "event_seq": seq, "revision": "0", "request_id": "receipt-unknown-1",
    })["delivery_state"] == "unknown"
    with pytest.raises(Busy):
        runtime.dispatch(dot, "acquire", {
            "event_seq": seq, "revision": "0", "request_id": "not-replay-1",
        })
    with store._lock, store._connection:
        store._connection.execute(
            "UPDATE messenger_actions SET status='accepted',receipt=? WHERE id='action_fixture'",
            ('{"receipt":"synthetic-only"}',),
        )
    terminal = runtime.dispatch(manager, "reconcile", {
        "event_seq": seq, "revision": "0", "request_id": "receipt-terminal-1",
    })
    assert terminal["delivery_state"] == "sent"
    assert terminal["receipt_ref"] == "messenger:action_fixture"
    done = runtime.dispatch(manager, "complete", {
        "event_seq": seq, "revision": "0", "request_id": "done-1",
        "lease_token": lease["lease_token"], "epoch": lease["epoch"],
    })
    assert done["state"] == "completed"
    assert store._connection.execute(
        "SELECT COUNT(*) FROM messenger_actions"
    ).fetchone()[0] == 1


def test_rejected_foreign_principal_and_unverified_dot_binding(context):
    runtime, store, seq, dot, manager, cid, binding = context
    with pytest.raises(AccessDenied):
        runtime.dispatch(
            UserPrincipal(manager.user_id, "outsider", "user"),
            "acquire", {"event_seq": seq, "revision": "0", "request_id": "outsider-1"},
        )
    with pytest.raises(AccessDenied):
        runtime.dispatch(
            UserPrincipal(manager.user_id, "manager", "owner",
                          messenger_accounts=("telegram:other",)),
            "acquire", {"event_seq": seq, "revision": "0", "request_id": "wrong-acct-1"},
        )
    binding.chmod(0o644)
    with pytest.raises(AccessDenied):
        runtime.dispatch(dot, "acquire", {
            "event_seq": seq, "revision": "0", "request_id": "dot-revoked-1",
        })
    assert store._connection.execute(
        "SELECT COUNT(*) FROM question_coordination"
    ).fetchone()[0] == 0

def test_mcp_tools_preserve_current_messenger_and_read_only_permissions(context):
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    runtime, store, seq, dot, manager, cid, binding = context
    service = UserIOService(store, NoGenerator(), NoOutbox())
    service.question_runtime = runtime
    surface = UserIOMcpSurface(store, service)
    allowed = {t["name"] for t in surface.tool_manifest(principal=manager)["tools"]}
    assert "userio.messenger.question.acquire" in allowed
    readonly = UserPrincipal(manager.user_id, manager.username, manager.role, read_only=True)
    hidden = {t["name"] for t in surface.tool_manifest(principal=readonly)["tools"]}
    assert "userio.messenger.question.acquire" not in hidden
    args = {"event_seq": seq, "revision": "0", "request_id": "mcp-acquire-001"}
    assert surface.dispatch(
        "userio.messenger.question.acquire", args, principal=readonly
    ) == {"ok": False, "error": "read_only_token"}
    result = UserIOToolDispatcher(store, service).dispatch(
        "userio.messenger.question.acquire", args, principal=manager,
    )
    assert result["ok"] is True
    assert result["question"]["holder"] == "manager"
    assert surface.dispatch(
        "userio.messenger.question.audit", {"event_seq": seq}, principal=manager,
    )["question"][0]["action"] == "acquire"


def test_existing_http_service_auth_can_claim_only_bound_dot_source(context):
    import threading
    from http.server import ThreadingHTTPServer
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen

    from universal_userio.http_api import handler

    runtime, store, seq, dot, manager, cid, binding = context
    service = UserIOService(store, NoGenerator(), NoOutbox())
    owner_token = "fixture-service-token-is-not-real"
    server = ThreadingHTTPServer(("127.0.0.1", 0),
                                 handler(service, token=owner_token))
    service.question_runtime.dot_binding_path = binding
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        def post(headers, operation, args):
            request = Request(
                "http://127.0.0.1:" + str(server.server_port) + "/v1/questions/operation",
                data=json.dumps({"operation": operation, "arguments": args}).encode(),
                headers={**headers, "Content-Type": "application/json"}, method="POST",
            )
            try:
                with urlopen(request, timeout=4) as resp:
                    return resp.status, json.loads(resp.read())
            except HTTPError as resp:
                return resp.code, json.loads(resp.read())
        args = {"event_seq": seq, "revision": "0", "request_id": "dot-http-acquire"}
        unauthenticated = post({}, "acquire", args)
        assert unauthenticated[0] == 403
        authorized = post({"Authorization": "Bearer " + owner_token}, "acquire", args)
        assert authorized[0] == 200
        assert authorized[1]["question"]["holder"] == "dot"
        assert post({"Authorization": "Bearer " + owner_token},
                    "audit", {"event_seq": seq})[1]["question"][0]["action"] == "acquire"
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=3)


def test_provider_send_is_fenced_against_the_original_action(context):
    runtime, store, seq, dot, manager, cid, binding = context
    lease = runtime.dispatch(manager, "acquire", {
        "event_seq": seq, "revision": "0", "request_id": "manager-send-claim",
    })
    runtime.dispatch(manager, "result_saved", {
        "event_seq": seq, "revision": "0", "request_id": "result-for-send",
        "epoch": lease["epoch"], "lease_token": lease["lease_token"],
        "result_ref": "messenger:action_fixture",
    })
    row = store._connection.execute(
        "SELECT envelope FROM messenger_actions WHERE id='action_fixture'"
    ).fetchone()
    original = json.loads(row[0])
    proof = {
        "event_seq": seq, "revision": "0", "epoch": lease["epoch"],
        "lease_token": lease["lease_token"],
    }
    started = runtime.before_existing_messenger_send(manager, original, proof)
    assert started["action_id"] == "action_fixture"
    assert store._connection.execute(
        "SELECT delivery_state FROM question_coordination"
    ).fetchone()[0] == "unknown"
    with pytest.raises(Busy):
        runtime.before_existing_messenger_send(manager, original, proof)
    with store._lock, store._connection:
        store._connection.execute(
            "UPDATE messenger_actions SET status='accepted',receipt=? WHERE id='action_fixture'",
            ('{"receipt":"synthetic-only"}',),
        )
    reconciled = runtime.after_existing_messenger_receipt(manager, started)
    assert reconciled["delivery_state"] == "sent"
    done = runtime.dispatch(manager, "complete", {
        "event_seq": seq, "revision": "0", "request_id": "finished-sent",
        "epoch": lease["epoch"], "lease_token": lease["lease_token"],
    })
    assert done["state"] == "completed"
    assert store._connection.execute(
        "SELECT COUNT(*) FROM messenger_actions"
    ).fetchone()[0] == 1

def test_legacy_draft_send_cannot_bypass_claimed_source_but_neighbor_remains_free(context):
    import hashlib
    import time

    runtime, store, seq, dot, manager, cid, binding = context
    runtime.dispatch(manager, "acquire", {
        "event_seq": seq, "revision": "0", "request_id": "guard-legacy-claim",
    })
    evt = store.workspace_events()["events"][0]
    original_id = str(evt["message_id"])
    conv = store.conversation(cid)
    assert conv is not None
    with store._lock, store._connection:
        for draft_id, source_key in (
            ("draft_claimed_exact", original_id),
            ("draft_unrelated_neighbor", "unrelated-fixture-message"),
        ):
            store._connection.execute(
                "INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) "
                "VALUES (?,?,?,?,?,?)",
                (manager.user_id, draft_id, cid, "Offline draft", "proposed", time.time()),
            )
            store._connection.execute(
                "INSERT INTO draft_reply_origins VALUES (?,?,?,?,?,?,?,?)",
                (manager.user_id, draft_id, cid, "telegram:123456789",
                 str(conv["peer_id"]), source_key, "1",
                 hashlib.sha256(b"original").hexdigest()),
            )
    with pytest.raises(PermissionError, match="question_requires_original_fenced_messenger_action"):
        store.claim_draft_send("draft_claimed_exact", user_id=manager.user_id)
    assert store.draft("draft_claimed_exact", user_id=manager.user_id).status == "proposed"
    neighbor = store.claim_draft_send("draft_unrelated_neighbor", user_id=manager.user_id)
    assert neighbor.status == "proposed"  # returned pre-transition immutable draft
    assert store.draft("draft_unrelated_neighbor", user_id=manager.user_id).status == "sending"

def test_actual_messenger_approve_requires_question_fence_before_fake_provider_io(tmp_path):
    from universal_userio.mcp_dispatch import UserIOToolDispatcher

    class FakeProvider:
        account_ref = "telegram:899000123"
        operations = {"reply", "history", "read"}
        def __init__(self):
            self.calls = []
        def execute(self, envelope):
            self.calls.append(envelope)
            return {
                "account_ref": self.account_ref,
                "peer_id": envelope["peer_id"],
                "provider_message_id": "93",
                "receipt": "fake-provider-receipt",
            }

    store = SQLiteUserIOStore(tmp_path / "real-userio.sqlite3")
    try:
        provider = FakeProvider()
        service = UserIOService(store, NoGenerator(), NoOutbox())
        service.messenger_providers = {provider.account_ref: provider}
        store.register_account(
            account_id=provider.account_ref, provider="telegram",
            display_name="Fake provider", can_read=True, can_reply=True,
            credential_ref="telegram-qr:offline",
        )
        source_id = provider.account_ref + "|8899:77"
        cid, _ = service.receive(InboxMessage(
            "telegram", source_id, "real-fixture-owner",
            "Please reply", 10.0, peer_id="8899", conversation_kind="direct",
            sender_is_bot=False,
        ), route_id="telegram", account_ref=provider.account_ref)
        with store._lock, store._connection:
            store._connection.execute(
                "UPDATE workspace_events SET eligible=1 WHERE message_id=?",
                (source_id,),
            )
        seq = int(store.workspace_events()["events"][0]["seq"])
        runtime = QuestionRuntime(
            store, key=b"synthetic-backend-messenger-hmac-key-of-32-bytes",
            dot_binding_path=tmp_path / "nonexistent-dot-binding",
        )
        service.question_runtime = runtime
        owner = store.owner()
        manager = UserPrincipal(
            owner.user_id, owner.username, owner.role,
            messenger_accounts=(provider.account_ref,),
        )
        api = UserIOToolDispatcher(store, service)
        proposed = api.dispatch("userio.messenger.propose", {
            "account_ref": provider.account_ref, "conversation_id": cid,
            "source_message_id": source_id, "action": "reply",
            "payload": {"text": "Fixture-approved answer"},
            "request_id": "fixture-reply-request-0000001",
        }, principal=manager)
        assert proposed["ok"] is True, proposed
        action = proposed["action"]
        lease = runtime.dispatch(manager, "acquire", {
            "event_seq": seq, "revision": "0", "request_id": "claim-provider-1",
        })
        runtime.dispatch(manager, "result_saved", {
            "event_seq": seq, "revision": "0", "request_id": "result-provider-1",
            "lease_token": lease["lease_token"], "epoch": lease["epoch"],
            "result_ref": "messenger:" + action["id"],
        })
        approval = {
            "action_id": action["id"], "expected_hash": action["hash"], "confirm": True,
        }
        refused = api.dispatch("userio.messenger.approve", approval, principal=manager)
        assert not refused["ok"] and refused["error"] == "current_question_lease_required"
        assert provider.calls == []
        proof = {
            "event_seq": seq, "revision": "0", "epoch": lease["epoch"],
            "lease_token": lease["lease_token"],
        }
        accepted = api.dispatch("userio.messenger.approve", {
            **approval, "question": proof,
        }, principal=manager)
        assert accepted["ok"] is True, accepted
        assert accepted["action"]["status"] == "accepted"
        assert accepted["action"]["question_reconciliation"]["state"] == "sent"
        assert len(provider.calls) == 1
        assert api.dispatch("userio.messenger.approve", {
            **approval, "question": proof,
        }, principal=manager)["action"]["status"] == "accepted"
        assert len(provider.calls) == 1
        completed = runtime.dispatch(manager, "complete", {
            "event_seq": seq, "revision": "0", "request_id": "completed-provider-1",
            "epoch": lease["epoch"], "lease_token": lease["lease_token"],
        })
        assert completed["receipt_ref"] == "messenger:" + action["id"]
    finally:
        store.close()


def reference_acquire_evaluator(raw):
    from universal_userio.question_coordination import _acquire_blocker
    request = json.loads(raw)
    facts = request["input"]
    row = {"state":facts["state"], "delivery_state":facts["delivery_state"],
           "receipt_ref":facts["has_receipt"], "result_ref":facts["has_result"]}
    result = _acquire_blocker(row)
    return json.dumps({"version":1, "request_id":request["request_id"],
                       "ok":True, "result":{"blocker":result}}).encode()


def check_actual_acquire_uses_selected_core(context, evaluator):
    _runtime, store, seq, dot, manager, _cid, binding = context
    seen = []

    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        assert request["operation"] == "question.acquire_blocker"
        assert set(request["input"]) == {"state", "delivery_state", "has_receipt", "has_result"}
        return evaluator(raw)

    # Compose the selected binding via the real service/registry, not by
    # injecting a different evaluator into the coordinator test double.
    import os
    import sys
    from types import SimpleNamespace
    from unittest.mock import patch
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust", "USERIO_CONNECTORS_V1":"[]"}), \
         patch.dict(sys.modules, {"_userio_core":SimpleNamespace(evaluate=evaluate)}):
        service = UserIOService(store, NoGenerator(), NoOutbox())
    assert service.connector_registry.read_evaluator is evaluate
    runtime = QuestionRuntime(store, key=b"synthetic-existing-lease-key-long-32",
                              dot_binding_path=binding)
    runtime.coordinator.clock = lambda: 1000.0

    def acquire(principal, request_id):
        return runtime.dispatch(principal, "acquire", {"event_seq":seq, "revision":"0",
                                                       "request_id":request_id})

    first = acquire(dot, "native-claim")
    assert first["holder"] == "dot" and first["epoch"] == 1
    assert seen[0]["input"] == {"state":None, "delivery_state":None,
                               "has_receipt":False, "has_result":False}
    assert acquire(dot, "native-claim")["idempotent"] is True
    assert len(seen) == 1
    with pytest.raises(AccessDenied):
        acquire(None, "native-unauthorized")
    assert len(seen) == 1
    with pytest.raises(Busy, match="^already_claimed$"):
        acquire(manager, "native-busy")
    assert len(seen) == 2

    # The same durable question is projected from synthetic snapshots. Existing
    # authority, lease and journal operations are never delegated to the core.
    cases = [
        ("completed", "unknown", None, None, "question_unavailable"),
        ("paused", "sent", None, None, "question_unavailable"),
        ("handoff", "failed", "fixture-ref", None, "question_unavailable"),
        ("transferring", "in_flight", None, None, "question_unavailable"),
        ("active", "unknown", "fixture-ref", "fixture-result", "delivery_receipt_must_be_reconciled"),
        ("active", "in_flight", None, None, "delivery_receipt_must_be_reconciled"),
        ("active", "sent", None, "fixture-result", "terminal_delivery_receipt_incomplete"),
        ("active", "failed", "fixture-ref", None, "terminal_delivery_receipt_incomplete"),
    ]
    for index, (state, delivery, receipt, result, reason) in enumerate(cases):
        with store._connection:
            store._connection.execute(
                "UPDATE question_coordination SET state=?,delivery_state=?,receipt_ref=?,result_ref=?",
                (state, delivery, receipt, result))
        with pytest.raises(Busy, match="^"+reason+"$"):
            acquire(manager, f"native-blocked-{index}")
        assert seen[-1]["input"] == {"state":state, "delivery_state":delivery,
                                      "has_receipt":bool(receipt), "has_result":bool(result)}
        row = store._connection.execute(
            "SELECT state,delivery_state,holder,epoch FROM question_coordination").fetchone()
        assert tuple(row) == (state, delivery, "dot", 1)

    # A settled expired claim can adopt completion only, not create a new send.
    with store._connection:
        store._connection.execute("UPDATE question_coordination SET state='active',delivery_state='sent',"
                                  "receipt_ref='fixture-receipt',result_ref='fixture-result',lease_expires_at=999")
    later = acquire(manager, "native-adopt")
    assert later["holder"] == "manager" and later["epoch"] == 2
    assert later["result_ref"] == "fixture-result"
    assert len(seen) == 11


def test_actual_acquire_uses_selected_core(context):
    check_actual_acquire_uses_selected_core(context, reference_acquire_evaluator)


@pytest.mark.parametrize("bad", [True, "already_claimed", [], {"private":"detail"}])
def test_acquire_malformed_core_fails_closed_without_claiming(context, bad):
    from universal_userio.rust_core_binding import CoreBindingError
    _runtime, store, seq, dot, _manager, _cid, binding = context
    def evaluate(raw):
        req = json.loads(raw)
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":{"blocker":bad}}).encode()
    store._core_read_evaluator = evaluate
    runtime = QuestionRuntime(store, key=b"synthetic-existing-lease-key-long-32", dot_binding_path=binding)
    with pytest.raises(CoreBindingError):
        runtime.dispatch(dot, "acquire", {"event_seq":seq, "revision":"0", "request_id":"native-malformed"})
    assert store._connection.execute("SELECT count(*) FROM question_coordination").fetchone()[0] == 0
    assert store._connection.execute("SELECT count(*) FROM question_operations").fetchone()[0] == 0


def test_acquire_selected_blocker_is_used_without_fallback(context):
    _runtime, store, seq, dot, _manager, _cid, binding = context
    def evaluate(raw):
        req = json.loads(raw)
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":{"blocker":"question_unavailable"}}).encode()
    store._core_read_evaluator = evaluate
    runtime = QuestionRuntime(store, key=b"synthetic-existing-lease-key-long-32", dot_binding_path=binding)
    with pytest.raises(Busy, match="^question_unavailable$"):
        runtime.dispatch(dot, "acquire", {"event_seq":seq, "revision":"0", "request_id":"native-decline"})
    assert store._connection.execute("SELECT count(*) FROM question_coordination").fetchone()[0] == 0
    assert store._connection.execute("SELECT count(*) FROM question_operations").fetchone()[0] == 0


def reference_completion_evaluator(raw):
    req = json.loads(raw)
    if req["operation"] == "question.acquire_blocker":
        return reference_acquire_evaluator(raw)
    assert req["operation"] == "question.complete_ready"
    facts = req["input"]
    ready = (facts["delivery_state"] in {"sent", "failed"}
             and facts["has_receipt"] and facts["has_result"])
    return json.dumps({"version":1, "request_id":req["request_id"],
                       "ok":True, "result":{"ready":ready}}).encode()


def check_actual_completion_uses_selected_core(context, evaluator):
    _runtime, store, seq, dot, manager, _cid, binding = context
    seen = []

    def evaluate(raw):
        request = json.loads(raw)
        if request["operation"] == "question.complete_ready":
            assert set(request["input"]) == {"delivery_state", "has_receipt", "has_result"}
            seen.append(request["input"])
        return evaluator(raw)

    import os
    import sys
    from types import SimpleNamespace
    from unittest.mock import patch
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust", "USERIO_CONNECTORS_V1":"[]"}), \
         patch.dict(sys.modules, {"_userio_core":SimpleNamespace(evaluate=evaluate)}):
        service = UserIOService(store, NoGenerator(), NoOutbox())
    assert service.connector_registry.read_evaluator is evaluate
    runtime = QuestionRuntime(store, key=b"synthetic-existing-lease-key-long-32", dot_binding_path=binding)
    args = {"event_seq":seq, "revision":"0"}
    lease = runtime.dispatch(manager, "acquire", {**args, "request_id":"complete-native-claim"})
    fence = {"epoch":lease["epoch"], "lease_token":lease["lease_token"]}
    def complete(req, principal=manager, proof=fence):
        return runtime.dispatch(principal, "complete", {**args, **proof, "request_id":req})

    with pytest.raises(Rejected, match="defined_delivery_and_result_required"):
        complete("complete-no-result")
    runtime.dispatch(manager, "result_saved", {
        **args, **fence, "request_id":"complete-result", "result_ref":"messenger:action_fixture"})
    runtime.coordinator.reserve_delivery(manager, seq, "0", fence["lease_token"], fence["epoch"],
                                        "outgoing-fixture-id-123456")
    with store._connection:
        store._connection.execute("UPDATE messenger_actions SET status='sending' WHERE id='action_fixture'")
    unknown = runtime.dispatch(manager, "reconcile", {**args, "request_id":"complete-unknown"})
    assert unknown["delivery_state"] == "unknown" and unknown["receipt_ref"] is None
    with pytest.raises(Rejected, match="defined_delivery_and_result_required"):
        complete("complete-no-receipt")
    before = list(seen)
    with pytest.raises(AccessDenied):
        complete("complete-foreign-holder", principal=dot)
    with pytest.raises(AccessDenied):
        complete("complete-wrong-token", proof={**fence, "lease_token":"not-the-lease"})
    assert seen == before
    assert store._connection.execute("SELECT state FROM question_coordination").fetchone()[0] == "active"
    # Only the original persisted journal action supplies the exact receipt.
    with store._connection:
        store._connection.execute("UPDATE messenger_actions SET status='accepted',receipt=? WHERE id='action_fixture'",
                                  ('{"receipt":"synthetic-only"}',))
    settled = runtime.dispatch(manager, "reconcile", {**args, "request_id":"complete-settled"})
    assert settled["delivery_state"] == "sent" and settled["receipt_ref"] == "messenger:action_fixture"
    done = complete("complete-success")
    assert done["state"] == "completed" and done["delivery_state"] == "sent"
    assert done["result_ref"] == done["receipt_ref"] == "messenger:action_fixture"
    replay = complete("complete-success")
    assert replay == {**done, "idempotent":True}
    assert store._connection.execute("SELECT count(*) FROM messenger_actions").fetchone()[0] == 1
    assert seen == [
        {"delivery_state":"none", "has_receipt":False, "has_result":False},
        {"delivery_state":"unknown", "has_receipt":False, "has_result":True},
        {"delivery_state":"sent", "has_receipt":True, "has_result":True},
    ]


def test_actual_completion_uses_selected_core(context):
    check_actual_completion_uses_selected_core(context, reference_completion_evaluator)


@pytest.mark.parametrize("bad", [True, 1, "true", None, {"private":"detail"}])
def test_completion_invalid_or_forged_ready_cannot_create_terminal_evidence(context, bad):
    from universal_userio.rust_core_binding import CoreBindingError
    _runtime, store, seq, _dot, manager, _cid, binding = context

    def evaluate(raw):
        req = json.loads(raw)
        if req["operation"] == "question.acquire_blocker":
            return reference_acquire_evaluator(raw)
        assert req["operation"] == "question.complete_ready"
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":{"ready":bad}}).encode()

    store._core_read_evaluator = evaluate
    runtime = QuestionRuntime(store, key=b"synthetic-existing-lease-key-long-32", dot_binding_path=binding)
    args = {"event_seq":seq, "revision":"0"}
    lease = runtime.dispatch(manager, "acquire", {**args, "request_id":"complete-malformed-claim"})
    with pytest.raises(CoreBindingError):
        runtime.dispatch(manager, "complete", {**args, "request_id":"complete-malformed-response",
                                                "epoch":lease["epoch"], "lease_token":lease["lease_token"]})
    row = store._connection.execute(
        "SELECT state,delivery_state,result_ref,receipt_ref FROM question_coordination").fetchone()
    assert tuple(row) == ("active", "none", None, None)
    assert store._connection.execute(
        "SELECT count(*) FROM question_operations WHERE request_id='complete-malformed-response'").fetchone()[0] == 0


def test_selected_completion_denial_never_falls_back_after_exact_receipt(context):
    def deny(raw):
        req = json.loads(raw)
        if req["operation"] == "question.acquire_blocker":
            return reference_acquire_evaluator(raw)
        return json.dumps({"version":1, "request_id":req["request_id"],
                           "ok":True, "result":{"ready":False}}).encode()
    with pytest.raises(Rejected, match="defined_delivery_and_result_required"):
        check_actual_completion_uses_selected_core(context, deny)
    store = context[1]
    row = store._connection.execute(
        "SELECT state,delivery_state,result_ref,receipt_ref FROM question_coordination").fetchone()
    assert tuple(row) == ("active", "sent", "messenger:action_fixture", "messenger:action_fixture")
    assert store._connection.execute(
        "SELECT count(*) FROM question_operations WHERE request_id='complete-success'").fetchone()[0] == 0
