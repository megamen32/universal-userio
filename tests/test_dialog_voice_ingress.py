import pytest

from universal_userio.inbound_connector import enrich_voice_message


def test_voice_event_is_enriched_once_and_keeps_voice_attachment():
    message = {
        "message": "",
        "media": {"kind": "voice", "media_handle": "voice-7", "mime_type": "audio/ogg"},
    }
    calls = []

    def download(handle):
        calls.append(handle)
        return {"dataBase64": "YXVkaW8=", "mimeType": "audio/ogg", "filename": "voice.ogg"}

    result = enrich_voice_message(message, download=download, transcribe=lambda data, mime: "hello")

    assert result["body"] == "[Voice message]\nhello"
    assert result["attachments"] == [{
        "kind": "voice", "content_type": "audio/ogg", "filename": "voice.ogg",
        "provider_ref": "voice-7", "transcript": "hello", "transcription_status": "completed",
    }]
    assert calls == ["voice-7"]


def test_voice_failure_keeps_message_visible_and_is_retryable_without_duplication():
    message = {"message": "", "media": {"kind": "voice", "media_handle": "voice-8"}}
    first = enrich_voice_message(message, download=lambda _: (_ for _ in ()).throw(TimeoutError()),
                                 transcribe=lambda *_: "never")
    assert first["body"] == "[Voice message]"
    assert first["attachments"][0]["transcription_status"] == "retryable"

    second = enrich_voice_message(message, download=lambda _: {"dataBase64": "YQ==", "mimeType": "audio/ogg"},
                                  transcribe=lambda *_: "retried")
    assert second["body"] == "[Voice message]\nretried"
    assert second["attachments"][0]["transcription_status"] == "completed"


def test_text_event_is_unchanged():
    message = {"message": "ordinary text"}
    assert enrich_voice_message(message, download=lambda _: pytest.fail("downloaded"),
                                transcribe=lambda *_: pytest.fail("transcribed")) == message


def test_voice_retry_queue_deduplicates_and_retries_the_same_event():
    from universal_userio.inbound_connector import VoiceRetryQueue

    queue = VoiceRetryQueue()
    attempts = []
    task = "telegram:123|42:9"

    queue.add(task, lambda: attempts.append(task) or True)
    queue.add(task, lambda: attempts.append("duplicate") or True)

    assert queue.pending == 1
    assert queue.retry_once() is True
    assert attempts == [task]
    assert queue.pending == 0


def test_voice_retry_queue_keeps_failed_work_retryable():
    from universal_userio.inbound_connector import VoiceRetryQueue

    queue = VoiceRetryQueue()
    attempts = []
    queue.add("voice-9", lambda: attempts.append(1) or False)

    assert queue.retry_once() is False
    assert queue.pending == 1
    assert attempts == [1]


def test_voice_retry_queue_stops_after_max_attempts():
    from universal_userio.inbound_connector import VoiceRetryQueue

    queue = VoiceRetryQueue(max_attempts=3, base_backoff=0)
    attempts = []
    queue.add("voice-max", lambda: attempts.append(1) or False)

    assert queue.retry_once() is False
    assert queue.retry_once() is False
    assert queue.retry_once() is False
    assert queue.pending == 0
    assert attempts == [1, 1, 1]
