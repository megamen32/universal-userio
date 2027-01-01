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

    received = []
    result = enrich_voice_message(message, download=download,
                                  transcribe=lambda data, mime: received.append((data, mime)) or "hello")

    assert received == [(b"audio", "audio/ogg")]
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


def test_durable_voice_retry_survives_queue_recreation(tmp_path):
    import sqlite3
    from universal_userio.inbound_connector import VoiceRetryQueue

    class Store:
        def __init__(self):
            import threading
            self._lock = threading.RLock()
            self._connection = sqlite3.connect(tmp_path / "retries.db")

    store = Store()
    calls = []
    record = {"entry": {"user_id": "u", "account_ref": "a"},
              "payload": {"route_id": "telegram", "account_id": "a", "event": {}}}
    first = VoiceRetryQueue(store, lambda item: calls.append(item) or False, retry_delay=0)
    assert first.add("voice-9", lambda: False, record=record)
    restarted = VoiceRetryQueue(store, lambda item: calls.append(item) or True, retry_delay=0)
    assert restarted.pending == 1
    assert restarted.retry_once() is True
    assert restarted.pending == 0
    assert calls == [record]


def test_voice_retry_worker_is_started_by_runtime_and_processes_existing_work():
    from universal_userio.inbound_connector import VoiceRetryQueue

    queue = VoiceRetryQueue()
    calls = []
    assert hasattr(queue, "start_background")
    queue.start_background()
    try:
        queue.add("voice-startup", lambda: calls.append("retried") or True)
        deadline = __import__("time").monotonic() + 2
        while not calls and __import__("time").monotonic() < deadline:
            __import__("time").sleep(0.01)
        assert calls == ["retried"]
    finally:
        queue.close()


def test_runtime_starts_voice_retry_worker_at_service_start():
    runtime_source = open("src/universal_userio/runtime.py").read()
    main_source = runtime_source.split("def main() -> None:", 1)[1]
    assert "voice_retries = _voice_retry_queue(service)" in main_source
    assert "voice_retries.start_background()" in main_source
    assert main_source.index("voice_retries.start_background()") < main_source.index("server.serve_forever")


def test_durable_voice_retry_uses_backoff_and_stops_at_attempt_limit(tmp_path):
    import sqlite3
    import threading
    from universal_userio.inbound_connector import VoiceRetryQueue

    class Store:
        def __init__(self):
            self._connection = sqlite3.connect(tmp_path / "backoff.db",
                                               check_same_thread=False)
            self._lock = threading.RLock()

    store = Store()
    record = {"entry": {"user_id": "u", "account_ref": "a"},
              "payload": {"route_id": "telegram", "account_id": "a", "event": {}}}
    queue = VoiceRetryQueue(store, lambda item: False, retry_delay=5, max_attempts=2)
    assert queue.add("voice-limit", lambda: False, record=record)
    with store._lock:
        store._connection.execute(
            "UPDATE voice_transcription_retries SET next_attempt=0")
        store._connection.commit()
    assert queue.retry_once() is False
    with store._lock:
        row = store._connection.execute(
            "SELECT attempts, next_attempt FROM voice_transcription_retries").fetchone()
    assert row[0] == 1
    assert row[1] >= 5
    with store._lock:
        store._connection.execute(
            "UPDATE voice_transcription_retries SET next_attempt=0")
        store._connection.commit()
    assert queue.retry_once() is False
    assert queue.pending == 0


def test_parallel_durable_retry_claim_executes_saved_row_once(tmp_path):
    import sqlite3
    import threading
    from universal_userio.inbound_connector import VoiceRetryQueue

    class Store:
        _lock = threading.RLock()
        _connection = sqlite3.connect(tmp_path / "claims.db", check_same_thread=False)

    store = Store()
    entered, release = threading.Event(), threading.Event()
    calls = []

    def work(record):
        calls.append(record)
        entered.set()
        release.wait(3)
        return True

    record = {"entry": {"user_id": "u"}, "payload": {}}
    first = VoiceRetryQueue(store, work)
    second = VoiceRetryQueue(store, work)
    first.add("voice-claim", lambda: False, record=record)
    threads = [threading.Thread(target=q.retry_once) for q in (first, second)]
    threads[0].start()
    try:
        assert entered.wait(1)
        threads[1].start()
        threads[1].join(.2)
        assert calls == [record]
    finally:
        release.set()
        for thread in threads:
            if thread.ident:
                thread.join(3)
        store._connection.close()
    assert calls == [record]


def test_distinct_stores_for_one_database_cannot_retry_same_row_concurrently(tmp_path):
    import sqlite3
    import threading
    from universal_userio.inbound_connector import VoiceRetryQueue

    class Store:
        def __init__(self):
            self._lock = threading.RLock()
            self._connection = sqlite3.connect(tmp_path / "shared.db", check_same_thread=False)

    first_store, second_store = Store(), Store()
    entered, release = threading.Event(), threading.Event()
    calls, results = [], []

    def work(record):
        calls.append(record)
        entered.set()
        release.wait(5)
        return True

    record = {"entry": {"user_id": "u"}, "payload": {}}
    first = VoiceRetryQueue(first_store, work)
    second = VoiceRetryQueue(second_store, work)
    first.add("voice-claim", lambda: False, record=record)
    threads = [threading.Thread(target=lambda queue=queue: results.append(queue.retry_once()))
               for queue in (first, second)]
    threads[0].start()
    try:
        assert entered.wait(1)
        threads[1].start()
        threads[1].join(1)
        assert not threads[1].is_alive(), "second consumer must not enter the provider"
        assert results == [False]
        assert calls == [record]
    finally:
        release.set()
        for thread in threads:
            if thread.ident:
                thread.join(5)
        first_store._connection.close()
        second_store._connection.close()
    assert calls == [record]
    assert results == [False, True]


def _hold_voice_claim_before_effect(database, entered, release):
    import sqlite3
    import threading
    from types import SimpleNamespace
    from universal_userio.inbound_connector import VoiceRetryQueue

    store = SimpleNamespace(_lock=threading.RLock(), _connection=sqlite3.connect(database))
    def work(_record):
        entered.set()
        release.wait(10)  # Fixture stops before any download/transcription effect.
        return False

    try:
        VoiceRetryQueue(store, work).retry_once()
    finally:
        store._connection.close()


def test_voice_claim_releases_on_process_exit_before_effect(tmp_path):
    import multiprocessing
    import sqlite3
    import threading
    from types import SimpleNamespace
    from universal_userio.inbound_connector import VoiceRetryQueue

    database = str(tmp_path / "process-claims.db")
    store = SimpleNamespace(_lock=threading.RLock(), _connection=sqlite3.connect(database))
    effects = []
    record = {"entry": {"user_id": "u"}, "payload": {}}
    queue = VoiceRetryQueue(store, lambda item: effects.append(item) or True)
    queue.add("voice-process-claim", lambda: False, record=record)
    context = multiprocessing.get_context("spawn")
    entered, release = context.Event(), context.Event()
    child = context.Process(target=_hold_voice_claim_before_effect,
                            args=(database, entered, release))
    child.start()
    try:
        assert entered.wait(5)
        assert queue.retry_once() is False
        assert effects == []
        assert queue.pending == 1
        child.terminate()
        child.join(5)
        assert not child.is_alive()
        assert queue.retry_once() is True
        assert effects == [record]
        assert queue.pending == 0
    finally:
        if child.is_alive():
            release.set()
            child.join(5)
        if child.is_alive():
            child.terminate()
            child.join(5)
        store._connection.close()


def test_voice_claim_error_preserves_job_and_background_recovers(tmp_path, caplog):
    import threading
    import time
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.inbound_connector import VoiceRetryQueue

    path = tmp_path / "restore.db"
    sidecar = tmp_path / "restore.db.voice-retry.lock"
    unrelated = tmp_path / "unrelated-fixture"
    unrelated.write_text("unchanged")
    sidecar.symlink_to(unrelated)
    store = SQLiteUserIOStore(path)
    seen, done = [], threading.Event()
    record = {"entry": {"user_id": "u"}, "payload": {}}

    def work(item):
        seen.append(item)
        done.set()
        return True

    queue = VoiceRetryQueue(store, work)
    queue.add("saved-voice", lambda: False, record=record)
    try:
        # A bad lock must never permit the provider or discard the durable row.
        assert queue.retry_once() is False
        assert queue.retry_once() is False
        assert queue.pending == 1
        assert seen == []
        queue.start_background()
        assert not done.wait(0.6)
        assert queue.pending == 1
        assert unrelated.read_text() == "unchanged"
        warnings = [r for r in caplog.records if "voice retry claim" in r.message]
        assert len(warnings) == 1
        assert str(tmp_path) not in warnings[0].message
        sidecar.unlink()  # Remove only the test-created invalid symlink.
        assert done.wait(2)
        deadline = time.monotonic() + 2
        while queue.pending and time.monotonic() < deadline:
            time.sleep(0.01)
        assert queue.pending == 0
        assert seen == [record]
    finally:
        queue.close()
        store.close()


def test_runtime_serves_saved_retry_without_waiting_for_new_voice(tmp_path, monkeypatch):
    import threading
    from universal_userio.runtime import build_service
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.inbound_connector import VoiceRetryQueue, _voice_retry_queue

    path = tmp_path / "restore.db"
    previous = SQLiteUserIOStore(path)
    record = {"entry": {"user_id": "u"}, "payload": {}}
    VoiceRetryQueue(previous, None).add("saved-voice", lambda: False, record=record)
    previous.close()
    done, seen = threading.Event(), []
    def work(service, item):
        seen.append(item)
        done.set()
        return True
    monkeypatch.setattr("universal_userio.inbound_connector._retry_voice_record", work)
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator", lambda **_: object())
    service = build_service({"USERIO_DB_PATH": str(path),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:1/v1", "USERIO_AI_TOKEN": "fixture",
        "USERIO_AI_MODEL": "fixture"})
    try:
        # Constructing the service (also used by stdio) must not start a worker.
        # The HTTP runtime owns the retry consumer and starts it before serving.
        assert not hasattr(service, "voice_retry_queue")
        assert not done.is_set()
        voice_retries = _voice_retry_queue(service)
        voice_retries.start_background()
        assert done.wait(2)
        assert seen == [record]
    finally:
        if hasattr(service, "voice_retry_queue"):
            service.voice_retry_queue.close()
        service._store.close()
