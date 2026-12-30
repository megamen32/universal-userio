from __future__ import annotations

import ast
import json
import logging
import sqlite3
import subprocess
import sys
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


def test_database_warmup_never_opens_the_database_in_this_process(tmp_path, monkeypatch):
    # Closing any descriptor of the database drops the POSIX locks of the whole process. Another process then
    # takes itself for the last one and deletes the WAL in use: "disk I/O error" and two writers with two WALs.
    # Newer SQLite builds survive the second half of this test, so the first half guards the rule itself.
    database = tmp_path / "userio.sqlite3"
    connection = sqlite3.connect(database)
    connection.execute("PRAGMA journal_mode=WAL")
    connection.execute("CREATE TABLE t(x)")
    connection.commit()
    wal = Path(str(database) + "-wal")
    expected, inode, records = database.stat().st_size + wal.stat().st_size, wal.stat().st_ino, []

    def refuse(self, *_args, **_kwargs):
        raise OSError("opened in the process of the store")

    with monkeypatch.context() as patch:
        patch.setattr(Path, "open", refuse)
        start_database_warmup(database, record=records.append).join(timeout=10)
    assert records == [expected]

    subprocess.run([sys.executable, "-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]);"
                    "c.execute('select * from t').fetchall(); c.close()", str(database)], check=True)
    assert wal.stat().st_ino == inode
    connection.execute("INSERT INTO t VALUES(1)")
    connection.commit()
    connection.close()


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
