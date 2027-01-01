"""Durable local request and secretary job receipts."""

from __future__ import annotations

import os
import sqlite3
import time
from dataclasses import dataclass
from typing import Any

from .common import _bounded_text, _single_line

@dataclass(frozen=True)
class PendingRequest:
    event_seq: int
    request_id: str
    draft_1_id: str
    draft_2_id: str
    resolution_mode: str
    last_error: str = ""
    deep_session_id: str = ""
    deep_terminal_error: str = ""
    deep_started_at: float = 0.0


@dataclass(frozen=True)
class SecretaryDeepJob:
    job_id: str
    conversation_id: str
    event_seq: int
    request_id: str
    actor: str
    session_id: str = ""
    session_url: str = ""
    terminal_phase: str = ""
    result: str = ""
    error: str = ""
    session_started_at: float = 0.0


class PendingRequestStore:
    """Persist correlation and pending result receipts; never ingest source history."""

    def __init__(self, path: str) -> None:
        directory = os.path.dirname(path) or "."
        os.makedirs(directory, mode=0o700, exist_ok=True)
        self._connection = sqlite3.connect(path)
        if path != ":memory:":
            os.chmod(path, 0o600)
        self._connection.execute("PRAGMA journal_mode=WAL")
        self._connection.execute("""
            CREATE TABLE IF NOT EXISTS pending_requests (
                event_seq INTEGER PRIMARY KEY,
                request_id TEXT NOT NULL UNIQUE,
                draft_1_id TEXT NOT NULL DEFAULT '',
                draft_2_id TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_attempt_at REAL NOT NULL DEFAULT 0,
                terminal INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                resolution_mode TEXT NOT NULL DEFAULT '',
                deep_session_id TEXT NOT NULL DEFAULT '',
                deep_terminal_error TEXT NOT NULL DEFAULT ''
            )
        """)
        self._connection.execute("""
            CREATE TABLE IF NOT EXISTS secretary_deep_jobs (
                job_id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                event_seq INTEGER NOT NULL,
                request_id TEXT NOT NULL,
                actor TEXT NOT NULL,
                session_id TEXT NOT NULL DEFAULT '',
                session_url TEXT NOT NULL DEFAULT '',
                terminal_phase TEXT NOT NULL DEFAULT '',
                result_text TEXT NOT NULL DEFAULT '',
                last_error TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL,
                updated_at REAL NOT NULL
            )
        """)
        columns = {
            str(row[1]) for row in self._connection.execute(
                "PRAGMA table_info(pending_requests)"
            ).fetchall()
        }
        migrations = {
            "draft_1_id": "TEXT NOT NULL DEFAULT ''",
            "draft_2_id": "TEXT NOT NULL DEFAULT ''",
            "attempts": "INTEGER NOT NULL DEFAULT 0",
            "next_attempt_at": "REAL NOT NULL DEFAULT 0",
            "terminal": "INTEGER NOT NULL DEFAULT 0",
            "last_error": "TEXT",
            "resolution_mode": "TEXT NOT NULL DEFAULT ''",
            "deep_session_id": "TEXT NOT NULL DEFAULT ''",
            "deep_terminal_error": "TEXT NOT NULL DEFAULT ''",
            "deep_started_at": "REAL NOT NULL DEFAULT 0",
        }
        for column, definition in migrations.items():
            if column not in columns:
                self._connection.execute(
                    f"ALTER TABLE pending_requests ADD COLUMN {column} {definition}"
                )
        deep_columns = {str(row[1]) for row in self._connection.execute(
            "PRAGMA table_info(secretary_deep_jobs)"
        )}
        if "session_started_at" not in deep_columns:
            self._connection.execute("ALTER TABLE secretary_deep_jobs ADD COLUMN session_started_at REAL NOT NULL DEFAULT 0")
        self._connection.commit()

    @staticmethod
    def _secretary_deep_job(row: sqlite3.Row | tuple[Any, ...]) -> SecretaryDeepJob:
        return SecretaryDeepJob(
            job_id=str(row[0]), conversation_id=str(row[1]), event_seq=int(row[2]),
            request_id=str(row[3]), actor=str(row[4]), session_id=str(row[5] or ""),
            session_url=str(row[6] or ""), terminal_phase=str(row[7] or ""),
            result=str(row[8] or ""), error=str(row[9] or ""),
            session_started_at=float(row[10] or 0),
        )

    def secretary_job(self, job_id: str) -> SecretaryDeepJob | None:
        row = self._connection.execute(
            """SELECT job_id,conversation_id,event_seq,request_id,actor,session_id,
                      session_url,terminal_phase,result_text,last_error,session_started_at
               FROM secretary_deep_jobs WHERE job_id=?""",
            (job_id,),
        ).fetchone()
        return self._secretary_deep_job(row) if row is not None else None

    def add_secretary_job(self, job: dict[str, Any]) -> SecretaryDeepJob:
        identity = (
            _single_line(job.get("job_id"), 128),
            _single_line(job.get("conversation_id"), 512),
            int(job.get("event_seq") or 0),
            _single_line(job.get("triage_request_id"), 512),
            _single_line(job.get("actor"), 128),
        )
        if not all((identity[0], identity[1], identity[3], identity[4])) or identity[2] <= 0:
            raise RuntimeError("UserIO secretary deep job has incomplete identity")
        remote_session = _single_line(job.get("session_id"), 512)
        remote_url = _single_line(job.get("session_url"), 1000)
        now = time.time()
        with self._connection:
            existing = self.secretary_job(identity[0])
            if existing is None:
                self._connection.execute(
                    """INSERT INTO secretary_deep_jobs
                       (job_id,conversation_id,event_seq,request_id,actor,session_id,
                        session_url,created_at,updated_at)
                       VALUES (?,?,?,?,?,?,?,?,?)""",
                    (*identity, remote_session, remote_url, now, now),
                )
            else:
                if (
                    existing.conversation_id, existing.event_seq,
                    existing.request_id, existing.actor,
                ) != identity[1:]:
                    raise RuntimeError("secretary deep-job identity conflict")
                if remote_session and existing.session_id and remote_session != existing.session_id:
                    raise RuntimeError("secretary deep-job session identity conflict")
                if remote_url and existing.session_url and remote_url != existing.session_url:
                    raise RuntimeError("secretary deep-job session URL conflict")
                self._connection.execute(
                    """UPDATE secretary_deep_jobs
                       SET session_id=COALESCE(NULLIF(session_id,''),?),
                           session_url=COALESCE(NULLIF(session_url,''),?),updated_at=?
                       WHERE job_id=?""",
                    (remote_session, remote_url, now, identity[0]),
                )
        stored = self.secretary_job(identity[0])
        assert stored is not None
        return stored

    def set_secretary_session(
        self, job_id: str, *, session_id: str, session_url: str,
    ) -> SecretaryDeepJob:
        session = _single_line(session_id, 512)
        url = _single_line(session_url, 1000)
        if not session:
            raise ValueError("secretary deep-job session binding is required")
        with self._connection:
            current = self.secretary_job(job_id)
            if current is None:
                raise KeyError("secretary deep job not found")
            if current.session_id and current.session_id != session:
                raise RuntimeError("secretary deep-job session identity conflict")
            if current.session_url and url and current.session_url != url:
                raise RuntimeError("secretary deep-job session URL conflict")
            url = current.session_url or url
            self._connection.execute(
                """UPDATE secretary_deep_jobs SET session_id=?,session_url=?,updated_at=?
                   WHERE job_id=?""",
                (session, url, time.time(), job_id),
            )
        stored = self.secretary_job(job_id)
        assert stored is not None
        return stored

    def set_secretary_terminal(
        self, job_id: str, *, phase: str, result: str = "", error: str = "",
    ) -> SecretaryDeepJob:
        if phase not in {"completed", "failed"}:
            raise ValueError("unsupported secretary deep-job terminal phase")
        clean_result = _bounded_text(result, 20_000)
        clean_error = _bounded_text(error, 2_000)
        if phase == "completed" and not clean_result:
            raise ValueError("completed secretary deep job requires result")
        if phase == "failed" and not clean_error:
            raise ValueError("failed secretary deep job requires error")
        with self._connection:
            current = self.secretary_job(job_id)
            if current is None:
                raise KeyError("secretary deep job not found")
            if current.terminal_phase and current.terminal_phase != phase:
                raise RuntimeError("secretary deep-job terminal phase conflict")
            if current.result and clean_result and current.result != clean_result:
                raise RuntimeError("secretary deep-job result conflict")
            if current.error and clean_error and current.error != clean_error:
                raise RuntimeError("secretary deep-job error conflict")
            self._connection.execute(
                """UPDATE secretary_deep_jobs
                   SET terminal_phase=?,result_text=?,last_error=?,updated_at=?
                   WHERE job_id=?""",
                (
                    current.terminal_phase or phase,
                    current.result or clean_result,
                    current.error or clean_error,
                    time.time(), job_id,
                ),
            )
        stored = self.secretary_job(job_id)
        assert stored is not None
        return stored

    def remove_secretary_job(self, job_id: str) -> None:
        with self._connection:
            self._connection.execute(
                "DELETE FROM secretary_deep_jobs WHERE job_id=?", (job_id,),
            )

    def add(
        self, event_seq: int, request_id: str, draft_ids: tuple[str, str],
        resolution_mode: str = "",
    ) -> None:
        with self._connection:
            row = self._connection.execute(
                """SELECT request_id,draft_1_id,draft_2_id,resolution_mode
                   FROM pending_requests
                   WHERE event_seq=?""", (event_seq,),
            ).fetchone()
            identity = (request_id, draft_ids[0], draft_ids[1], resolution_mode)
            if row is not None:
                if tuple(str(value) for value in row) != identity:
                    raise RuntimeError("pending request identity conflict")
                return
            self._connection.execute(
                """INSERT INTO pending_requests
                   (event_seq,request_id,draft_1_id,draft_2_id,resolution_mode,created_at)
                   VALUES (?,?,?,?,?,?)""",
                (event_seq, *identity, time.time()),
            )

    def list(self, limit: int = 20) -> list[PendingRequest]:
        rows = self._connection.execute(
            """SELECT event_seq,request_id,draft_1_id,draft_2_id,resolution_mode,last_error,
                      deep_session_id,deep_terminal_error,deep_started_at
               FROM pending_requests WHERE terminal=0 AND next_attempt_at<=?
               ORDER BY event_seq LIMIT ?""",
            (time.time(), max(1, min(int(limit), 100))),
        ).fetchall()
        return [
            PendingRequest(
                int(row[0]), str(row[1]), str(row[2]), str(row[3]), str(row[4]),
                str(row[5] or ""), str(row[6] or ""), str(row[7] or ""),
                float(row[8] or 0),
            )
            for row in rows
        ]

    def set_deep_session(self, event_seq: int, session_id: str) -> None:
        value = _single_line(session_id, 512)
        if not value:
            raise ValueError("deep session id is required")
        with self._connection:
            row = self._connection.execute(
                "SELECT deep_session_id FROM pending_requests WHERE event_seq=?",
                (event_seq,),
            ).fetchone()
            if row is None:
                raise KeyError("pending request not found")
            current = str(row[0] or "")
            if current and current != value:
                raise RuntimeError("deep session identity conflict")
            self._connection.execute(
                "UPDATE pending_requests SET deep_session_id=?,deep_started_at=CASE WHEN deep_started_at=0 THEN ? ELSE deep_started_at END WHERE event_seq=?",
                (value, time.time(), event_seq),
            )

    def secretary_session_started(self, job_id: str) -> float:
        with self._connection:
            self._connection.execute("UPDATE secretary_deep_jobs SET session_started_at=? WHERE job_id=? AND session_started_at=0",
                                     (time.time(), job_id))
        state = self.secretary_job(job_id)
        if state is None:
            raise KeyError("secretary job not found")
        return state.session_started_at

    def deep_lane_owner(self) -> tuple[str, str] | None:
        row = self._connection.execute("""
            SELECT kind,identity FROM (
                SELECT 'web' AS kind,job_id AS identity,session_started_at AS started
                FROM secretary_deep_jobs WHERE session_id!='' AND terminal_phase=''
                UNION ALL
                SELECT 'notice',CAST(event_seq AS TEXT),deep_started_at
                FROM pending_requests WHERE deep_session_id!='' AND deep_terminal_error=''
            ) ORDER BY started LIMIT 1
        """).fetchone()
        return (str(row[0]), str(row[1])) if row else None

    def set_deep_terminal(
        self, event_seq: int, *, session_id: str = "", error_code: str,
    ) -> None:
        session = _single_line(session_id, 512)
        code = _single_line(error_code, 128)
        if not code:
            raise ValueError("deep terminal error code is required")
        with self._connection:
            row = self._connection.execute(
                "SELECT deep_session_id,deep_terminal_error FROM pending_requests WHERE event_seq=?",
                (event_seq,),
            ).fetchone()
            if row is None:
                raise KeyError("pending request not found")
            current_session, current_error = str(row[0] or ""), str(row[1] or "")
            if current_session and session and current_session != session:
                raise RuntimeError("deep terminal session identity conflict")
            if current_error and current_error != code:
                raise RuntimeError("deep terminal error identity conflict")
            self._connection.execute(
                """UPDATE pending_requests SET deep_session_id=?,deep_terminal_error=?
                   WHERE event_seq=?""",
                (current_session or session, current_error or code, event_seq),
            )

    def remove(self, event_seq: int) -> None:
        with self._connection:
            self._connection.execute(
                "DELETE FROM pending_requests WHERE event_seq=?", (event_seq,)
            )

    def record_failure(
        self, event_seq: int, error: str, *, terminal: bool = False,
        retry_after_seconds: float = 30.0,
    ) -> None:
        """Quarantine uncertain outcomes and back off transient action failures."""
        with self._connection:
            changed = self._connection.execute(
                """UPDATE pending_requests SET attempts=attempts+1,last_error=?,
                   next_attempt_at=?,terminal=? WHERE event_seq=?""",
                (
                    _single_line(error, 1000),
                    time.time() + max(5.0, float(retry_after_seconds)),
                    int(terminal), event_seq,
                ),
            ).rowcount
        if changed != 1:
            raise KeyError("pending request not found")
