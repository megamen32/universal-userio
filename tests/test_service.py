from __future__ import annotations

import pytest

from account_bindings import enroll
from universal_userio.contracts import InboxMessage
from universal_userio.adapters import DirectProviderOutbox, inbox_message_from_envelope
from universal_userio.service import DeliveryUnavailableError, UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, *, conversation_id: str, latest_message: InboxMessage) -> str:
        return f"Thanks for: {latest_message.body}"


class Outbox:
    def __init__(self) -> None:
        self.calls = []

    def send_reply(self, *, route_id: str, conversation_id: str, draft_id: str, body: str) -> str:
        self.calls.append((route_id, conversation_id, draft_id, body))
        return "delivery-receipt-1"


def test_message_to_draft_to_approved_outbox_reply(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    account_ref = "telegram:fixture"
    enroll(store, account_ref, "telegram")
    outbox = Outbox()
    service = UserIOService(store, Generator(), outbox)
    message = InboxMessage("telegram", f"{account_ref}|chat:1", "chat", "hello", 1.0, peer_id="chat")

    conversation_id, accepted = service.receive(message, route_id="telegram-reply", account_ref=account_ref)
    draft = service.propose(conversation_id, message)
    approved = service.approve(draft.id)

    assert accepted is True
    assert approved.status == "approved"
    assert outbox.calls == [("telegram-reply", conversation_id, draft.id, "Thanks for: hello")]
    assert store.conversation(conversation_id)["drafts"][0]["outbox_receipt"] == "delivery-receipt-1"


def test_duplicate_ingress_is_suppressed_and_rejection_never_sends(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    outbox = Outbox()
    service = UserIOService(store, Generator(), outbox)
    message = InboxMessage("vk", "42", "customer", "question", 1.0)

    conversation_id, accepted = service.receive(message, route_id="vk-reply")
    _, duplicate = service.receive(message, route_id="vk-reply")
    draft = service.propose(conversation_id, message)
    rejected = store.reject(draft.id)

    assert accepted is True
    assert duplicate is False
    assert rejected.status == "rejected"
    assert outbox.calls == []
    try:
        service.approve(draft.id)
    except ValueError as error:
        assert str(error) == "draft is not approvable"
    else:
        raise AssertionError("rejected draft was sent")
    assert outbox.calls == []


def test_workspace_event_feed_survives_seen_duplicate_and_vacuum(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    first = InboxMessage("gmail:self", "m-001", "self@example.test", "/work alpha first", 1.0)
    second = InboxMessage("gmail:self", "m-002", "self@example.test", "/work alpha second", 2.0)
    outgoing = InboxMessage("gmail:self", "m-003", "self@example.test", "reply", 3.0, direction="outgoing")

    conversation_id, accepted = service.receive(first, route_id="workspace-test")
    service.receive(second, route_id="workspace-test")
    service.receive(outgoing, route_id="workspace-test")
    assert accepted is True
    assert service.receive(first, route_id="workspace-test")[1] is False
    store.set_conversation_account(conversation_id, "gmail-self")
    assert store.mark_seen(source="gmail:self", message_id="m-001") is True

    first_page = store.workspace_events(after=0, limit=1)
    assert first_page["head"] > 0
    assert len(first_page["events"]) == 1
    assert first_page["events"][0]["source"] == "gmail:self"
    assert first_page["events"][0]["message_id"] == "m-001"
    assert first_page["events"][0]["conversation_id"] == conversation_id
    assert first_page["events"][0]["account_ref"] == "gmail-self"
    assert first_page["events"][0]["route_id"] == "workspace-test"
    assert first_page["events"][0]["direction"] == "incoming"
    assert first_page["events"][0]["body"] == "/work alpha first"
    assert first_page["cursor"] == first_page["events"][0]["seq"]

    second_page = store.workspace_events(after=first_page["cursor"], limit=5)
    assert [entry["message_id"] for entry in second_page["events"]] == ["m-002"]
    assert second_page["cursor"] == second_page["head"]
    store._connection.execute("VACUUM")
    assert store.workspace_events(after=0, limit=5)["events"] == [
        *first_page["events"], *second_page["events"]
    ]


def test_workspace_event_cursor_is_per_user_and_validated(tmp_path) -> None:
    import pytest

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    second_user, _ = store.create_user("workspace-other", "correct horse battery staple")
    store.bind_channel_route(user_id=second_user.user_id, source="matrix", route_id="other")
    service.receive(InboxMessage("matrix", "owner-1", "owner", "owner body", 1.0,
                                 conversation_kind="direct"), route_id="owner")
    other_conv, _ = service.receive(
        InboxMessage("matrix", "other-1", "other", "other body", 2.0,
                     conversation_kind="direct"),
        route_id="other", user_id=second_user.user_id,
    )
    assert [entry["message_id"] for entry in store.workspace_events(after=0, user_id=second_user.user_id)["events"]] == ["other-1"]
    assert store.workspace_events(after=0)["events"][0]["message_id"] == "owner-1"
    assert store.workspace_events(after=0)["events"][0]["conversation_id"] != other_conv
    for after, limit in [(-1, 1), (0, 0), (0, 101), ("0", 1), (0, True)]:
        with pytest.raises(ValueError):
            store.workspace_events(after=after, limit=limit)


def test_workspace_event_feed_backfills_existing_messages_once(tmp_path) -> None:
    import sqlite3

    database = tmp_path / "userio.sqlite3"
    store = SQLiteUserIOStore(database)
    service = UserIOService(store, Generator(), Outbox())
    service.receive(InboxMessage(
        "matrix", "historical-1", "owner", "first", 1.0, conversation_kind="direct",
    ), route_id="matrix")
    service.receive(InboxMessage(
        "matrix", "historical-2", "owner", "second", 2.0, conversation_kind="direct",
    ), route_id="matrix")
    store.close()

    # An older database had messages but not the dedicated sequence journal.
    with sqlite3.connect(database) as connection:
        connection.execute("DROP TABLE workspace_events")
        connection.execute("DELETE FROM settings WHERE key='workspace_events_backfilled_v1'")

    upgraded = SQLiteUserIOStore(database)
    first = upgraded.workspace_events(after=0)["events"]
    assert [event["message_id"] for event in first] == ["historical-1", "historical-2"]
    upgraded.close()
    restarted = SQLiteUserIOStore(database)
    assert restarted.workspace_events(after=0)["events"] == first


def test_workspace_event_feed_does_not_retain_deleted_local_conversation(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    old_id, _ = service.receive(
        InboxMessage(
            "matrix", "remove-1", "owner", "private text", 1.0,
            conversation_kind="direct",
        ), route_id="matrix"
    )
    old_seq = store.workspace_events(after=0)["events"][0]["seq"]
    assert store.delete_conversation(old_id) is True
    assert store.workspace_events(after=0) == {"events": [], "cursor": 0, "head": 0}
    service.receive(InboxMessage(
        "matrix", "keep-2", "owner", "new text", 2.0, conversation_kind="direct",
    ), route_id="matrix")
    page = store.workspace_events(after=old_seq)
    assert [item["message_id"] for item in page["events"]] == ["keep-2"]
    assert page["cursor"] > old_seq


def test_gmail_source_approves_through_its_himalaya_outbox(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_account(
        account_id="gmail-careviolan", provider="gmail", display_name="owner-one@example.invalid",
        can_read=True, can_reply=True, credential_ref="himalaya:careviolan",
    )
    outbox = Outbox()
    class GmailOutbox:
        def __init__(self) -> None:
            self.calls = []
        def send_reply(self, **kwargs) -> str:
            self.calls.append(kwargs)
            return "himalaya:careviolan:draft"
    gmail_outbox = GmailOutbox()
    service = UserIOService(store, Generator(), outbox, gmail_outbox=gmail_outbox)
    conversation_id, _ = service.receive(
        InboxMessage("gmail:careviolan", "m-1", "sender", "hello", 1.0), route_id="gmail-read-only"
    )
    draft = service.prepare_manual_message(
        conversation_id, body="reply", request_id="service-gmail-outbox-0001")

    approved = service.approve(draft.id)
    assert approved.status == "approved"
    assert gmail_outbox.calls == [{"account": "careviolan", "sender": "owner-one@example.invalid", "recipient": "sender", "message_id": "m-1", "body": "reply", "draft_id": draft.id}]
    assert outbox.calls == []


def test_default_gmail_source_uses_registered_himalaya_account_for_approved_reply(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_account(
        account_id="gmail-megamen932", provider="gmail", display_name="owner-two@example.invalid",
        can_read=True, can_reply=True, credential_ref="himalaya:gmail",
    )

    class GmailOutbox:
        def __init__(self) -> None:
            self.calls = []

        def send_reply(self, **kwargs) -> str:
            self.calls.append(kwargs)
            return "himalaya:gmail:draft"

    gmail_outbox = GmailOutbox()
    service = UserIOService(store, Generator(), DirectProviderOutbox(), gmail_outbox=gmail_outbox)
    conversation_id, _ = service.receive(
        InboxMessage("gmail", "m-1", "owner-one@example.invalid", "/work read-only", 1.0),
        route_id="gmail-read-only",
    )
    store.set_conversation_account(conversation_id, "gmail")
    draft = service.prepare_manual_message(
        conversation_id, body="Verified result", request_id="service-gmail-default-0001")

    approved = service.approve(draft.id)
    assert approved.status == "approved"
    assert gmail_outbox.calls == [{
        "account": "gmail", "sender": "owner-two@example.invalid", "recipient": "owner-one@example.invalid",
        "message_id": "m-1", "body": "Verified result", "draft_id": draft.id,
    }]
    assert store.conversation(conversation_id)["drafts"][0]["outbox_receipt"] == "himalaya:gmail:draft"


def test_default_gmail_approval_refuses_non_reply_account_or_mismatched_binding(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_account(
        account_id="gmail-megamen932", provider="gmail", display_name="owner-two@example.invalid",
        can_read=True, can_reply=False, credential_ref="himalaya:gmail",
    )

    class GmailOutbox:
        def __init__(self) -> None:
            self.calls = []

        def send_reply(self, **kwargs) -> str:
            self.calls.append(kwargs)
            return "unexpected-send"

    gmail_outbox = GmailOutbox()
    service = UserIOService(store, Generator(), DirectProviderOutbox(), gmail_outbox=gmail_outbox)
    conversation_id, _ = service.receive(
        InboxMessage("gmail", "m-2", "owner-one@example.invalid", "hello", 1.0),
        route_id="gmail-read-only",
    )
    store.set_conversation_account(conversation_id, "gmail")
    draft = service.prepare_manual_message(
        conversation_id, body="reply", request_id="service-gmail-mismatch-0001")
    with pytest.raises(DeliveryUnavailableError, match="Gmail account is not configured"):
        service.approve(draft.id)

    store.register_account(
        account_id="gmail-megamen932", provider="gmail", display_name="owner-two@example.invalid",
        can_read=True, can_reply=True, credential_ref="himalaya:gmail",
    )
    assert not store.set_conversation_account(conversation_id, "careviolan")
    store.delete_draft(draft.id)
    assert store.set_conversation_account(conversation_id, "careviolan")
    draft = service.prepare_manual_message(
        conversation_id, body="reply", request_id="service-gmail-mismatch-0002")
    with pytest.raises(DeliveryUnavailableError, match="does not match source"):
        service.approve(draft.id)
    assert gmail_outbox.calls == []
    assert store.draft(draft.id).status == "proposed"



def test_canonical_inbox_envelope_contract() -> None:
    message = inbox_message_from_envelope(
        {"schema": "universal.inbox.message.v1", "source": "vk", "message_id": "m-1", "sender": "customer", "body": "hello"},
        received_at=1.0,
    )
    assert message.conversation_key == "vk:customer"
    assert message.message_id == "m-1"


def test_message_direction_is_preserved_in_conversation(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    message = inbox_message_from_envelope(
        {
            "schema": "universal.inbox.message.v1",
            "source": "phone",
            "message_id": "call-1-agent-1",
            "sender": "call-1",
            "body": "Здравствуйте",
            "direction": "outgoing",
        },
        received_at=1.0,
    )

    conversation_id, accepted = service.receive(message, route_id="phone")

    assert accepted is True
    assert store.conversation(conversation_id)["messages"] == [
        {
            "source": "phone",
            "message_id": "call-1-agent-1",
            "sender": "call-1",
            "body": "Здравствуйте",
            "direction": "outgoing",
            "received_at": 1.0,
            "seen_at": None,
            "edited_at": None,
            "provider_read": None,
        }
    ]

def test_identity_rule_enables_autosend_and_new_message_feed(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_identity(source="vk", external_id="42", identity_id="person_anna", display_name="Anna")
    store.set_rule(identity_id="person_anna", source="vk", route_id="vip-vk", mode="auto_send")
    outbox = Outbox()
    service = UserIOService(store, Generator(), outbox)
    message = InboxMessage("vk", "43", "42", "urgent", 1.0)

    conversation_id, accepted, draft = service.receive_and_plan(message, route_id="ordinary-vk")

    assert accepted is True
    assert draft is not None and draft.status == "approved"
    assert outbox.calls == [("vip-vk", conversation_id, draft.id, "Thanks for: urgent")]
    assert store.conversation(conversation_id)["identity_id"] == "person_anna"
    assert store.new_messages() == [{"source": "vk", "message_id": "43", "sender": "42", "body": "urgent", "received_at": 1.0, "conversation_id": conversation_id, "identity_id": "person_anna"}]
    assert store.mark_seen(source="vk", message_id="43") is True
    assert store.new_messages() == []


def test_ai_variants_are_independent_approvable_drafts(tmp_path) -> None:
    class VariantGenerator:
        def suggest(self, **_kwargs) -> str:
            return "fallback"

        def suggest_variants(self, **_kwargs):
            return ["formal reply", "friendly reply", ""]

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, VariantGenerator(), Outbox())
    message = InboxMessage("telegram", "1", "chat", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")

    drafts = service.propose_variants(conversation_id, message)

    assert [draft.body for draft in drafts] == ["formal reply", "friendly reply"]
    assert [draft["status"] for draft in store.conversation(conversation_id)["drafts"]] == ["proposed", "proposed"]


def test_context_aware_ai_receives_prior_messages(tmp_path) -> None:
    class ContextGenerator:
        def suggest(self, **_kwargs) -> str:
            return "unused"

        def suggest_with_context(self, **kwargs):
            self.history = kwargs["history"]
            return ["contextual reply"]

    generator = ContextGenerator()
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, generator, Outbox())
    first = InboxMessage("telegram", "1", "chat", "first", 1.0)
    second = InboxMessage("telegram", "2", "chat", "second", 2.0)
    conversation_id, _ = service.receive(first, route_id="telegram")
    service.receive(second, route_id="telegram")

    service.propose(conversation_id, second)

    assert [entry["body"] for entry in generator.history] == ["first"]


def test_account_registry_exposes_capabilities_not_browser_session(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_account(
        account_id="vk-sales", provider="vk", display_name="Sales VK", can_read=True, can_reply=True,
        credential_ref="secret://userio/vk-sales", enabled=True,
    )

    assert store.accounts() == [{
        "id": "vk-sales", "provider": "vk", "display_name": "Sales VK", "capabilities": ["read", "reply"],
        "credential_ref": "secret://userio/vk-sales", "enabled": True,
    }]


def test_send_policy_blocks_approval_but_keeps_drafts(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    store.set_user_preference("send_enabled", "0")
    message = InboxMessage("telegram", "m-policy", "alice", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")
    draft = service.prepare_manual_message(
        conversation_id, body="reply", request_id="service-send-policy-0001")
    assert draft.status == "proposed"
    import pytest
    with pytest.raises(DeliveryUnavailableError):
        service.approve(draft.id)


def test_audio_transcript_is_promoted_to_canonical_body_and_persisted(tmp_path) -> None:
    payload = {
        "schema": "universal.inbox.message.v1",
        "source": "telegram",
        "message_id": "chat:77",
        "sender": "chat",
        "body": "[Telegram voice]",
        "attachments": [{
            "kind": "voice",
            "content_type": "audio/ogg",
            "filename": "voice-77.ogg",
            "provider_ref": "77",
            "transcript": "Это автоматическая транскрипция.",
            "transcription_status": "completed",
            "transcription_model": "whisper-1",
        }],
    }
    message = inbox_message_from_envelope(payload, received_at=2.0)
    assert message.body == "Это автоматическая транскрипция."
    assert message.attachments[0]["transcript"] == "Это автоматическая транскрипция."

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    conversation_id, accepted = service.receive(message, route_id="telegram")
    assert accepted is True
    record = store.conversation(conversation_id)
    assert record["messages"][0]["body"] == "Это автоматическая транскрипция."
    attachment = record["messages"][0]["attachments"][0]
    assert attachment["transcript"] == "Это автоматическая транскрипция."
    assert attachment["transcription_status"] == "completed"
    assert attachment["transcription_model"] == "whisper-1"


def test_replayed_audio_enriches_old_placeholder_without_duplicate(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    placeholder = InboxMessage("telegram", "chat:88", "chat", "[Telegram voice]", 1.0)
    conversation_id, accepted = service.receive(placeholder, route_id="telegram")
    assert accepted is True

    enriched = inbox_message_from_envelope({
        "schema": "universal.inbox.message.v1",
        "source": "telegram",
        "message_id": "chat:88",
        "sender": "chat",
        "body": "[Telegram voice]",
        "attachments": [{
            "kind": "voice", "content_type": "audio/ogg", "filename": "voice-88.ogg",
            "transcript": "Старое голосовое теперь распознано.",
            "transcription_status": "completed", "transcription_model": "whisper-1",
        }],
    }, received_at=1.0)
    same_id, duplicate = service.receive(enriched, route_id="telegram")
    assert same_id == conversation_id
    assert duplicate is False
    record = store.conversation(conversation_id)
    assert len(record["messages"]) == 1
    assert record["messages"][0]["body"] == "Старое голосовое теперь распознано."
    assert record["messages"][0]["attachments"][0]["transcript"] == "Старое голосовое теперь распознано."


def test_long_audio_transcript_does_not_duplicate_ingress_prefix() -> None:
    transcript = "слово " * 3000
    prefix = transcript[:8000]
    message = inbox_message_from_envelope({
        "schema": "universal.inbox.message.v1",
        "source": "telegram",
        "message_id": "chat:long",
        "sender": "chat",
        "body": prefix,
        "attachments": [{
            "kind": "voice", "content_type": "audio/ogg", "filename": "long.ogg",
            "transcript": transcript, "transcription_status": "completed",
            "transcription_model": "whisper-1",
        }],
    }, received_at=3.0)
    assert message.body == transcript.strip()[:65_536]
    assert message.body.count(prefix[:100]) >= 1
    assert "[Транскрипция]" not in message.body


class _DraftNotifier:
    def __init__(self):
        self.calls = []

    def notify(self, **kwargs):
        self.calls.append(kwargs)
        return "notice-receipt"


def test_the_manual_draft_helper_notifies_when_asked(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    notifier = _DraftNotifier()
    service = UserIOService(
        store, Generator(), Outbox(), draft_notifier=notifier, draft_notification_delay_seconds=0
    )
    message = InboxMessage("telegram", "m-notify", "alice", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")

    # The helper still supports an explicit owner notification. The public
    # compose route does not ask for one: userio.messages.prepare must never
    # reach the provider (see tests/test_messages_prepare_no_send.py).
    draft = service.prepare_manual_message(
        conversation_id, body="reply", request_id="service-manual-notify-0001", notify=True)

    assert draft.status == "proposed"
    assert len(notifier.calls) == 1
    assert notifier.calls[0]["drafts"][0].id == draft.id


def test_receive_and_plan_does_not_notify_before_auto_send(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_identity(source="vk", external_id="42", identity_id="person_auto", display_name="Auto")
    store.set_rule(identity_id="person_auto", source="vk", route_id="vip-vk", mode="auto_send")
    notifier = _DraftNotifier()
    service = UserIOService(
        store, Generator(), Outbox(), draft_notifier=notifier, draft_notification_delay_seconds=0
    )

    _, accepted, draft = service.receive_and_plan(
        InboxMessage("vk", "auto-1", "42", "urgent", 1.0), route_id="ordinary-vk"
    )

    assert accepted is True
    assert draft is not None and draft.status == "approved"
    assert notifier.calls == []

def test_explicit_ai_variants_notify_once_as_one_approval_event(tmp_path) -> None:
    class VariantGenerator:
        def suggest(self, **_kwargs): return "fallback"
        def suggest_variants(self, **_kwargs): return ["one", "two"]
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    notifier = _DraftNotifier()
    service = UserIOService(
        store, VariantGenerator(), Outbox(), draft_notifier=notifier,
        draft_notification_delay_seconds=0,
    )
    message = InboxMessage("telegram", "m-variants", "alice", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")

    drafts = service.propose_for_approval(conversation_id, message, limit=3)

    assert [d.body for d in drafts] == ["one", "two"]
    assert len(notifier.calls) == 1
    assert [d.id for d in notifier.calls[0]["drafts"]] == [d.id for d in drafts]


def test_delayed_notification_skips_draft_already_approved(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    account_ref = "telegram:fixture"
    enroll(store, account_ref, "telegram")
    notifier = _DraftNotifier()
    service = UserIOService(store, Generator(), Outbox(), draft_notifier=notifier)
    message = InboxMessage("telegram", f"{account_ref}|alice:1", "alice", "hello", 1.0, peer_id="alice")
    conversation_id, _ = service.receive(message, route_id="telegram", account_ref=account_ref)
    draft = service.propose(conversation_id, message)
    service.approve(draft.id)

    service._notify_drafts_if_still_proposed([draft.id])

    assert notifier.calls == []

def test_delayed_notification_skips_deleted_draft(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    notifier = _DraftNotifier()
    service = UserIOService(store, Generator(), Outbox(), draft_notifier=notifier)
    message = InboxMessage("telegram", "m-fast-delete", "alice", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")
    draft = service.propose(conversation_id, message)
    store.delete_draft(draft.id)

    service._notify_drafts_if_still_proposed([draft.id])

    assert notifier.calls == []


def test_telegram_fallback_skips_draft_already_shown_by_browser(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    notifier = _DraftNotifier()
    service = UserIOService(store, Generator(), Outbox(), draft_notifier=notifier)
    message = InboxMessage("telegram", "browser-ack", "alice", "hello", 1.0)
    conversation_id, _ = service.receive(message, route_id="telegram")
    draft = service.propose(conversation_id, message)
    assert store.mark_drafts_browser_notified([draft.id]) == 1

    service._notify_drafts_if_still_proposed([draft.id])

    assert notifier.calls == []
