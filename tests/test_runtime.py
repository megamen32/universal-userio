from __future__ import annotations

import ast
import json
import logging
import threading
import time
from pathlib import Path

import pytest

from universal_userio.runtime import (
    SummaryCacheMaintenance, build_service, load_runtime_identity, start_database_warmup,
)


def test_http_server_queues_connection_bursts() -> None:
    source = Path(__file__).parents[1] / "src" / "universal_userio" / "runtime.py"
    tree = ast.parse(source.read_text(encoding="utf-8"))
    main = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "main")
    server = next(
        node
        for node in ast.walk(main)
        if isinstance(node, ast.ClassDef) and node.name == "UserIOHTTPServer"
    )
    backlog = next(
        node.value
        for node in server.body
        if isinstance(node, ast.Assign)
        and any(isinstance(target, ast.Name) and target.id == "request_queue_size" for target in node.targets)
    )
    assert isinstance(backlog, ast.Constant)
    assert backlog.value == 128


def test_summary_cache_maintenance_runs_only_when_due() -> None:
    now = [100.0]
    calls: list[float] = []
    maintenance = SummaryCacheMaintenance(
        lambda: calls.append(now[0]) or 3,
        interval_seconds=60,
        clock=lambda: now[0],
    )

    assert maintenance.run_if_due() == 0
    now[0] = 160.0
    assert maintenance.run_if_due() == 3
    assert maintenance.run_if_due() == 0
    assert calls == [160.0]


def test_runtime_identity_loads_strict_verified_release_file(tmp_path) -> None:
    release_file = tmp_path / ".userio-release.json"
    release_file.write_text(
        json.dumps(
            {
                "schema_version": 1,
                "commit": "a" * 40,
                "manifest_sha256": "b" * 64,
            }
        ),
        encoding="utf-8",
    )
    release_file.chmod(0o644)

    identity = load_runtime_identity(release_file)

    assert dict(identity) == {
        "schema_version": 1,
        "commit": "a" * 40,
        "manifest_sha256": "b" * 64,
        "verified": True,
    }
    with pytest.raises(TypeError):
        identity["verified"] = False


@pytest.mark.parametrize(
    "payload",
    [
        "not-json",
        json.dumps({"schema_version": 1, "commit": "a" * 40, "manifest_sha256": "b" * 64, "secret": "sentinel"}),
        json.dumps({"schema_version": "1", "commit": "a" * 40, "manifest_sha256": "b" * 64}),
        json.dumps({"schema_version": 1, "commit": "A" * 40, "manifest_sha256": "b" * 64}),
        json.dumps({"schema_version": 1, "commit": "a" * 40, "manifest_sha256": "short"}),
    ],
)
def test_runtime_identity_rejects_malformed_or_extra_data(tmp_path, payload: str) -> None:
    release_file = tmp_path / ".userio-release.json"
    release_file.write_text(payload, encoding="utf-8")
    release_file.chmod(0o644)

    assert dict(load_runtime_identity(release_file)) == {
        "schema_version": 1,
        "commit": None,
        "manifest_sha256": None,
        "verified": False,
    }


def test_runtime_identity_missing_or_wrong_mode_is_unverified(tmp_path) -> None:
    missing = tmp_path / "missing.json"
    assert load_runtime_identity(missing)["verified"] is False
    release_file = tmp_path / ".userio-release.json"
    release_file.write_text(
        json.dumps({"schema_version": 1, "commit": "a" * 40, "manifest_sha256": "b" * 64}),
        encoding="utf-8",
    )
    release_file.chmod(0o666)
    assert load_runtime_identity(release_file)["verified"] is False
    release_file.chmod(0o644)
    symlink = tmp_path / "release-link.json"
    symlink.symlink_to(release_file)
    assert load_runtime_identity(symlink)["verified"] is False


def test_runtime_builds_service_from_deployment_owned_configuration(tmp_path) -> None:
    environment = {
        "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "ai-secret",
        "USERIO_AI_MODEL": "business-model",
    }

    service = build_service(environment)

    assert service.__class__.__name__ == "UserIOService"


def test_runtime_enrolls_default_sms_and_named_chatgpt_once_before_binding(tmp_path, monkeypatch) -> None:
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator", lambda **_: object())
    session = tmp_path / "chatgpt-session.json"
    session.write_text('{"session_token":"synthetic"}', encoding="utf-8")
    environment = {
        "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "ai-secret",
        "USERIO_AI_MODEL": "business-model",
        "USERIO_SMS_GATEWAY_URL": "http://synthetic-gateway",
        "USERIO_SMS_GATEWAY_TOKEN": "synthetic-token",
        "USERIO_CHATGPT_SESSION_FILE": str(session),
    }

    first = build_service(environment)
    owner = first._store.default_user_id
    other, _ = first._store.create_user("other-user", "synthetic-password")
    assert {a["id"] for a in first._store.accounts(user_id=owner)} >= {"sms", "chatgpt"}
    assert first._store.accounts(user_id=other.user_id) == []
    first._store.close()

    second = build_service(environment)
    accounts = second._store.accounts(user_id=owner)
    assert [a["id"] for a in accounts if a["provider"] == "sms"] == ["sms"]
    assert [a["id"] for a in accounts if a["provider"] == "chatgpt"] == ["chatgpt"]
    second._store.close()


def test_runtime_does_not_reenroll_disabled_or_ambiguous_accounts(tmp_path, monkeypatch) -> None:
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator", lambda **_: object())
    environment = {
        "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "ai-secret",
        "USERIO_AI_MODEL": "business-model",
        "USERIO_SMS_GATEWAY_URL": "http://synthetic-gateway",
        "USERIO_SMS_GATEWAY_TOKEN": "synthetic-token",
    }
    first = build_service(environment)
    owner = first._store.default_user_id
    first._store.register_account(
        account_id="sms", provider="sms", display_name="disabled", can_read=True,
        can_reply=True, credential_ref="sms-native:default", enabled=False,
    )
    first._store.close()
    second = build_service(environment)
    assert second._store.accounts(user_id=owner)[0]["enabled"] is False
    second._store.close()

    ambiguous_path = tmp_path / "ambiguous.sqlite3"
    from universal_userio.store import SQLiteUserIOStore
    seeded_store = SQLiteUserIOStore(ambiguous_path)
    seeded_store.register_account(
        account_id="sms:one", provider="sms", display_name="one", can_read=True,
        can_reply=True, credential_ref="sms-agent:one",
    )
    seeded_store.register_account(
        account_id="sms:two", provider="sms", display_name="two", can_read=True,
        can_reply=True, credential_ref="sms-agent:two",
    )
    seeded_store.close()
    ambiguous = build_service({**environment, "USERIO_DB_PATH": str(ambiguous_path)})
    assert [a["id"] for a in ambiguous._store.accounts() if a["provider"] == "sms"] == [
        "sms:one", "sms:two",
    ]
    ambiguous._store.close()



def test_runtime_send_policy_defaults_enabled(tmp_path) -> None:
    environment = {
        "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "ai-secret",
        "USERIO_AI_MODEL": "business-model",
    }
    service = build_service(environment)
    assert service._store.send_enabled() is True


def test_runtime_configures_owner_draft_telegram_notifier(tmp_path) -> None:
    environment = {
        "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
        "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
        "USERIO_AI_TOKEN": "ai-secret",
        "USERIO_AI_MODEL": "business-model",
        "USERIO_TELEGRAM_QR_URL": "http://127.0.0.1:18095",
        "USERIO_TELEGRAM_QR_TOKEN": "bridge-token",
        "USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT": "Никита Розанов",
        "USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT_ID": "900000101",
        "USERIO_DRAFT_NOTIFY_TELEGRAM_ACCOUNT_REF": "telegram:900000103",
        "USERIO_DRAFT_NOTIFY_DELAY_SECONDS": "7",
    }
    service = build_service(environment)
    assert service.draft_notifier is not None
    assert service.draft_notifier.__class__.__name__ == "TelegramDraftApprovalNotifier"
    assert service.draft_notification_delay_seconds == 7.0


def test_database_warmup_starts_without_blocking_and_reads_database_and_wal(tmp_path, caplog):
    database = tmp_path / "userio.sqlite3"
    wal = tmp_path / "userio.sqlite3-wal"
    database.write_bytes(b"db" * 1024 * 1024)
    wal.write_bytes(b"wal" * 1024 * 1024)
    records = []
    logger = logging.getLogger("test.database_warmup")
    logger.setLevel(logging.INFO)

    with caplog.at_level(logging.INFO):
        started = time.monotonic()
        warmup = start_database_warmup(database, logger=logger, record=records.append)
        elapsed = time.monotonic() - started
    try:
        warmup.join(timeout=2)
    finally:
        warmup.close()

    assert elapsed < 0.1
    assert not warmup.is_alive()
    assert records == [(len(database.read_bytes()) + len(wal.read_bytes()))]
    assert "userio database warmup complete" in caplog.text


def test_database_warmup_missing_file_does_not_fail_start(tmp_path, caplog):
    records = []
    logger = logging.getLogger("test.database_warmup_missing")
    logger.setLevel(logging.INFO)
    with caplog.at_level(logging.INFO):
        warmup = start_database_warmup(tmp_path / "missing.sqlite3", logger=logger, record=records.append)
    try:
        warmup.join(timeout=2)
    finally:
        warmup.close()

    assert not warmup.is_alive()
    assert records == [0]
    assert "userio database warmup skipped" in caplog.text
    assert "userio database warmup complete" in caplog.text


def test_main_starts_database_warmup_before_serving(tmp_path, monkeypatch):
    import universal_userio.runtime as runtime

    database = tmp_path / "userio.sqlite3"
    database.write_bytes(b"database")
    read_complete = threading.Event()

    original_start = runtime.start_database_warmup

    def start_warmup(path):
        return original_start(path, record=lambda _bytes: read_complete.set())

    class WarmupMarker(RuntimeError):
        pass

    def fake_build_service(environment):
        assert environment["USERIO_DB_PATH"] == str(database)
        assert read_complete.wait(timeout=2), "main opened the service before database warmup"
        raise WarmupMarker

    monkeypatch.setattr(runtime, "start_database_warmup", start_warmup)
    monkeypatch.setattr(runtime, "build_service", fake_build_service)
    monkeypatch.setenv("USERIO_DB_PATH", str(database))
    monkeypatch.setenv("USERIO_API_TOKEN", "test-token")

    with pytest.raises(WarmupMarker):
        runtime.main()
