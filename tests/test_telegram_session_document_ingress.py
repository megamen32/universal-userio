"""Synthetic session-host receipts through passive ingress, not provider I/O."""
import pytest

from universal_userio import inbound_connector
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


ACCOUNT = "telegram:123"
PEER = "42"


@pytest.fixture
def incoming(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    store.register_account(
        account_id=ACCOUNT, provider="telegram", display_name="fixture",
        can_read=True, can_reply=False, credential_ref="fixture",
    )
    service = UserIOService(store, None, None)
    entry = {"user_id": store.owner().user_id, "account_ref": ACCOUNT}
    queued = []

    class Queue:
        def add(self, key, _work, *, record):
            queued.append((key, record))  # never run a download/transcription

    def forbidden(*_args, **_kwargs):
        pytest.fail("a passive metadata event must not download or transcribe")

    monkeypatch.setattr(inbound_connector, "_voice_retry_queue", lambda _: Queue())
    monkeypatch.setattr(inbound_connector, "_prepare_voice_event", forbidden)
    monkeypatch.setattr(inbound_connector, "enrich_voice_message", forbidden)

    def save(mid, *, media=None, text="", attachments=None):
        message = {
            "id": mid, "peer_id": int(PEER), "sender_id": int(PEER),
            "date": "2026-12-26T02:00:00Z", "message": text,
            "outgoing": False, "media": media,
        }
        if attachments is not None:
            message["attachments"] = attachments
        payload = {"route_id": "telegram", "account_id": ACCOUNT,
                   "event": {"event_type": "new_message", "cursor": str(mid), "message": message}}
        receipt = inbound_connector.ingest(service, entry, payload, 1700000000)
        row = store.message(receipt["message_id"], source="telegram", user_id=entry["user_id"])
        files = store.attachments_for_message(
            source="telegram", message_id=receipt["message_id"], user_id=entry["user_id"])
        return receipt, row, files

    yield save, queued
    store.close()


def test_document_without_caption_is_one_metadata_attachment_not_voice(incoming):
    save, queued = incoming
    media = {"present": True, "kind": "document", "mime_type": "audio/ogg",
             "file_name": "fixture.ogg", "size": 123, "id": 456,
             "media_handle": "synthetic-ephemeral-handle"}
    first, row, files = save(1, media=media)
    assert first["accepted"] and row["body"] == ""
    assert len(files) == 1
    attachment = files[0]
    assert (attachment["kind"], attachment["filename"], attachment["content_type"],
            attachment["size"], attachment["provider_media_id"]) == (
                "document", "fixture.ogg", "audio/ogg", 123, "document:456")
    assert (attachment["src"], attachment["transcript"],
            attachment["transcription_status"], attachment["provider_ref"]) == (None, None, None, None)
    assert queued == []

    # The session host can return another ephemeral handle for the same native
    # message. It must not replace the identity or create another attachment.
    replay, _, repeated = save(1, media=dict(media, media_handle="another-fixture-handle"))
    assert replay["accepted"] is False and repeated == files


@pytest.mark.parametrize("media", [None, {"present": False}, {"kind": "document"},
                                   {"present": False, "kind": "document", "id": 456}])
def test_no_reported_media_does_not_invent_attachment(incoming, media):
    save, queued = incoming
    _, row, files = save(2, media=media, text="ordinary text")
    assert row["body"] == "ordinary text" and files == [] and queued == []


def test_explicit_attachments_are_not_replaced_or_duplicated(incoming):
    save, queued = incoming
    _, row, files = save(3, media={"present": True, "kind": "document", "id": 789},
                         text="caption", attachments=[{"kind": "document",
                             "filename": "existing.txt", "content_type": "text/plain"}])
    assert row["body"] == "caption" and len(files) == 1
    assert files[0]["filename"] == "existing.txt" and queued == []


def test_voice_still_uses_existing_placeholder_and_retry(incoming):
    save, queued = incoming
    _, row, files = save(4, media={"present": True, "kind": "voice",
                                  "media_handle": "fixture-voice", "mime_type": "audio/ogg"})
    assert row["body"] == "[Voice message]" and len(files) == 1
    assert (files[0]["kind"], files[0]["provider_ref"],
            files[0]["transcription_status"]) == ("voice", "fixture-voice", "retryable")
    assert len(queued) == 1


def test_known_document_with_invalid_optional_metadata_has_no_fabricated_identity(incoming):
    save, queued = incoming
    _, row, files = save(5, media={"present": True, "kind": "document", "id": True,
                                  "file_name": "../fixture.ogg", "mime_type": "audio/ogg\r\n",
                                  "size": True})
    assert row["body"] == "" and len(files) == 1
    attachment = files[0]
    assert attachment["kind"] == "document"
    assert attachment["filename"] == "attachment-0"
    assert attachment["content_type"] == "application/octet-stream"
    assert attachment["size"] is None and "provider_media_id" not in attachment
    assert queued == []
