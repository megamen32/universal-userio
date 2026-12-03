from __future__ import annotations

import re

from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.store import SQLiteUserIOStore


POLICY = ConversationPolicy(route_id="fixture")


def _dml(trace: list[str], table: str) -> list[str]:
    return [statement for statement in trace
            if re.match(r"^\s*(INSERT|UPDATE|DELETE)\b", statement, re.IGNORECASE)
            and re.search(rf"\b{table}\b", statement, re.IGNORECASE)]


def _ingest(store: SQLiteUserIOStore, message: InboxMessage, conversation_id: str,
            *, account_ref: str = "") -> None:
    store.ingest(message, conversation_id=conversation_id, policy=POLICY,
                 account_ref=account_ref)


def test_unchanged_ingest_does_not_write_mirror_rows(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    message = InboxMessage(
        source="telegram", message_id="telegram:fixture|700:1", sender="Peer",
        body="same", received_at=10.0, sender_name="Peer name",
        conversation_kind="direct", peer_id="700",
    )
    conversation_id = "telegram:fixture:700"
    _ingest(store, message, conversation_id, account_ref="telegram:fixture")

    trace: list[str] = []
    store._connection.set_trace_callback(trace.append)
    _ingest(store, message, conversation_id, account_ref="telegram:fixture")

    assert _dml(trace, "messages") == []
    assert _dml(trace, "conversations") == []
    assert _dml(trace, "contact_names") == []
    store.close()


def test_unchanged_telegram_mirror_state_does_not_write(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    _ingest(
        store,
        InboxMessage("telegram", "telegram:fixture|700:1", "Peer", "same", 10.0,
                     conversation_kind="direct", peer_id="700"),
        "telegram:fixture:700",
        account_ref="telegram:fixture",
    )
    kwargs = dict(
        account_ref="telegram:fixture", peer_id="700", user_id=store.default_user_id,
        read_inbox_max_id=1, unread_count=4, unread_observed_at=100.0,
    )
    store.telegram_mirror_state(**kwargs)

    trace: list[str] = []
    store._connection.set_trace_callback(trace.append)
    store.telegram_mirror_state(**kwargs)

    assert _dml(trace, "telegram_read_state") == []
    assert _dml(trace, "messages") == []
    store.close()


def test_max_attachment_diff_preserves_transcript_and_skips_unchanged_snapshot(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    conversation_id = "max:peer"
    original = InboxMessage(
        "max", "max:peer:1", "peer", "caption", 10.0,
        conversation_kind="direct", peer_id="peer",
        attachments=({
            "idx": 0, "kind": "voice", "provider_ref": "voice-1",
            "transcript": "durable transcript", "transcription_status": "completed",
        },),
    )
    _ingest(store, original, conversation_id, account_ref="max:fixture")

    trace: list[str] = []
    store._connection.set_trace_callback(trace.append)
    _ingest(store, original, conversation_id, account_ref="max:fixture")

    assert _dml(trace, "message_attachments") == []

    metadata_only = InboxMessage(
        "max", "max:peer:1", "peer", "caption", 10.0,
        conversation_kind="direct", peer_id="peer", reconciliation=True,
        attachments=({
            "idx": 0, "kind": "voice", "provider_ref": "voice-1",
            "transcription_status": "not_requested",
        },),
    )
    trace.clear()
    _ingest(store, metadata_only, conversation_id, account_ref="max:fixture")

    attachment = store.attachments_for_message(source="max", message_id="max:peer:1")[0]
    assert attachment["transcript"] == "durable transcript"
    assert "durable transcript" in store.message(source="max", message_id="max:peer:1")["body"]
    assert _dml(trace, "message_attachments") == []
    store.close()


def test_unchanged_sms_reconciliation_does_not_write_body(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    message = InboxMessage(
        source="sms", message_id="sms-native:1", sender="+70000000000",
        body="same", received_at=10.0, reconciliation=True,
        conversation_kind="direct",
    )
    _ingest(store, message, "sms:conversation")

    trace: list[str] = []
    store._connection.set_trace_callback(trace.append)
    _ingest(store, message, "sms:conversation")

    assert _dml(trace, "messages") == []
    store.close()
