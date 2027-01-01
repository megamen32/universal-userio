"""Secretary deep-job methods of the dispatcher."""

from __future__ import annotations

import json
import sys
from typing import Any

from .agent import FastAgentTerminalError, SecretaryJobNotOwned
from .common import JsonHttpError, _bounded_text, _single_line
from .pending import SecretaryDeepJob


def _deep_access_denied(error: PermissionError | JsonHttpError) -> bool:
    if isinstance(error, PermissionError) or error.status == 403:
        return True
    if error.status != 409:
        return False
    # The existing /deep HTTP route maps PermissionError to 409. Only the
    # exact policy-refusal body proves this state, not an arbitrary conflict.
    try:
        return json.loads(error.detail) == {
            "error": "workspace policy no longer allows this chat",
        }
    except (TypeError, ValueError):
        return False


class SecretaryMixin:
    @staticmethod
    def _deep_event(result: dict[str, Any], event_seq: int) -> dict[str, Any]:
        event: dict[str, Any] = {}
        for key in ("event", "message"):
            value = result.get(key)
            if isinstance(value, dict):
                event.update(value)
        if not event:
            raise RuntimeError("UserIO deep response has no event payload")
        event["seq"] = int(event.get("seq") or event_seq)
        return event

    def _hydrate_deep_event(
        self, event_seq: int, request_id: str, actor: str,
    ) -> dict[str, Any]:
        deep = self.triage.deep(event_seq, request_id, actor)
        event = self._deep_event(deep, event_seq)
        deep_input = deep.get("input")
        history = deep_input.get("recent_context") if isinstance(deep_input, dict) else None
        if not isinstance(history, list):
            raise RuntimeError("UserIO deep response has no recent_context")
        event["recent_context"] = history
        event["cached_summary"] = str(deep_input.get("cached_summary") or "")
        followups = deep_input.get("owner_messages_after_current")
        if isinstance(followups, list) and followups:
            event["owner_messages_after_current"] = followups[:5]
        return event

    def _matching_secretary_jobs(self, event_seq: int) -> list[dict[str, Any]]:
        if self.deep_jobs is None:
            return []
        matches: list[dict[str, Any]] = []
        seen: set[str] = set()
        for job in self.deep_jobs.active():
            job_id = _single_line(job.get("job_id"), 128)
            if job_id and job_id not in seen and int(job.get("event_seq") or 0) == event_seq:
                seen.add(job_id)
                matches.append(job)
        return matches

    def _mirror_secretary_progress(
        self, event_seq: int, phase: str, *, session_id: str = "",
        session_url: str = "", result: str = "", error: str = "",
    ) -> None:
        """Best-effort bridge for a Telegram deep action that has a web job too."""
        if self.deep_jobs is None:
            return
        try:
            for job in self._matching_secretary_jobs(event_seq):
                status = _single_line(job.get("status"), 32).lower()
                bound_worker = _single_line(job.get("worker_id"), 128)
                if status == "accepted" and bound_worker != self.claims.worker_id:
                    job = self.deep_jobs.claim(str(job["job_id"]), self.claims.worker_id)
                elif status != "accepted" and bound_worker != self.claims.worker_id:
                    continue
                self.deep_jobs.progress(
                    str(job["job_id"]), phase, worker_id=self.claims.worker_id,
                    session_id=session_id, session_url=session_url,
                    result=_bounded_text(result, 20_000),
                    error=_bounded_text(error, 2_000),
                )
        except Exception as mirror_error:
            print(json.dumps({
                "event": "secretary_deep_mirror_deferred", "event_seq": event_seq,
                "phase": phase,
                "error": f"{type(mirror_error).__name__}: {_bounded_text(mirror_error, 500)}",
            }), file=sys.stderr, flush=True)

    def _claim_matching_secretary_jobs(self, event_seq: int) -> None:
        """Claim a coincident web request before the Telegram path launches work."""
        if self.deep_jobs is None:
            return
        try:
            for job in self._matching_secretary_jobs(event_seq):
                if (
                    _single_line(job.get("status"), 32).lower() == "accepted"
                    and _single_line(job.get("worker_id"), 128) != self.claims.worker_id
                ):
                    self.deep_jobs.claim(str(job["job_id"]), self.claims.worker_id)
        except Exception as claim_error:
            # Telegram HumanRequest is an independent explicit user action. A web-job
            # race must not break its established same-card path.
            print(json.dumps({
                "event": "secretary_deep_mirror_claim_deferred",
                "event_seq": event_seq,
                "error": f"{type(claim_error).__name__}: {_bounded_text(claim_error, 500)}",
            }), file=sys.stderr, flush=True)

    def _publish_secretary_terminal(self, state: SecretaryDeepJob) -> None:
        assert self.deep_jobs is not None
        self.deep_jobs.progress(
            state.job_id, state.terminal_phase, worker_id=self.claims.worker_id,
            session_id=state.session_id, session_url=state.session_url,
            result=state.result, error=state.error,
        )
        self.pending.remove_secretary_job(state.job_id)

    @staticmethod
    def _secretary_error(detail: str) -> str:
        return (
            "Глубокий разбор в Fast Agent не завершился; результат недоступен. "
            "Проверьте доступность сервиса и повторите попытку в UserIO. "
            "Технические подробности: " + _bounded_text(detail, 1_600)
        )

    def _process_secretary_job(self, job: dict[str, Any]) -> None:
        """Run one durable web-secretary job; callers never execute these concurrently."""
        assert self.deep_jobs is not None
        remote_status = _single_line(job.get("status"), 32).lower()
        remote_worker = _single_line(job.get("worker_id"), 128)
        if remote_status == "accepted":
            try:
                job = self.deep_jobs.claim(str(job.get("job_id") or ""), self.claims.worker_id)
            except JsonHttpError as claim_error:
                if "worker binding is immutable" in str(claim_error).casefold():
                    raise SecretaryJobNotOwned(str(claim_error)) from claim_error
                raise
        elif remote_status == "running":
            if remote_worker != self.claims.worker_id:
                raise SecretaryJobNotOwned(
                    "running UserIO secretary deep job belongs to another worker"
                )
        else:
            raise RuntimeError(f"unsupported active secretary deep-job status: {remote_status}")
        state = self.pending.add_secretary_job(job)
        if state.terminal_phase:
            self._publish_secretary_terminal(state)
            return

        lane = self.pending.deep_lane_owner()
        if lane is not None and lane != ("web", state.job_id):
            return

        if remote_status == "running" and (
            not _single_line(job.get("session_id"), 512)
            or not _single_line(job.get("session_url"), 1000)
            or not state.session_id or not state.session_url
        ):
            state = self.pending.set_secretary_terminal(
                state.job_id, phase="failed",
                error=self._secretary_error("Running UserIO secretary job has no exact Agent Herder session binding"),
            )
            self._publish_secretary_terminal(state)
            return

        denied = "Доступ к исходному чату отозван. Результат разбора недоступен."
        access_denied = False
        try:
            event = self._hydrate_deep_event(
                state.event_seq, state.request_id, state.actor,
            )
        except (PermissionError, JsonHttpError) as error:
            if not _deep_access_denied(error):
                raise
            access_denied = True
            if not state.session_id:
                state = self.pending.set_secretary_terminal(
                    state.job_id, phase="failed", error=denied,
                )
                self._publish_secretary_terminal(state)
                return
        if not access_denied:
            event["analysis_attempt"] = int(job.get("attempt") or 1)
            for field in ("source", "account_ref", "peer_id", "message_id"):
                if field in job and str(job[field] or "") != str(event.get(field) or ""):
                    state = self.pending.set_secretary_terminal(
                        state.job_id, phase="failed",
                        error="Не удалось начать разбор: данные исходного сообщения, аккаунт или чат изменились. Запустите новый разбор в UserIO.",
                    )
                    self._publish_secretary_terminal(state)
                    return
        session_id = state.session_id
        if not session_id:
            try:
                session_id = self.herder.start(event)
            except FastAgentTerminalError as start_error:
                failed_session = start_error.session_id
                if failed_session:
                    failed_url = self.herder.session_url(failed_session)
                    state = self.pending.set_secretary_session(
                        state.job_id, session_id=failed_session, session_url=failed_url,
                    )
                detail = _bounded_text(
                    f"{type(start_error).__name__}: {start_error}", 2_000,
                )
                state = self.pending.set_secretary_terminal(
                    state.job_id, phase="failed", error=self._secretary_error(detail),
                )
                self._publish_secretary_terminal(state)
                return
            session_url = self.herder.session_url(session_id)
            # The local fsync-backed transaction wins the race with remote progress:
            # a lost HTTP response can therefore only resume this exact session.
            state = self.pending.set_secretary_session(
                state.job_id, session_id=session_id, session_url=session_url,
            )
        session_url = state.session_url or self.herder.session_url(session_id)
        if not state.session_url and session_url:
            state = self.pending.set_secretary_session(
                state.job_id, session_id=session_id, session_url=session_url,
            )
        if not access_denied:
            self.deep_jobs.progress(
                state.job_id, "running", worker_id=self.claims.worker_id,
                session_id=session_id, session_url=session_url,
            )
        try:
            poll = getattr(self.herder, "poll", None)
            completed = (poll(session_id, state.event_seq,
                              started_at=self.pending.secretary_session_started(state.job_id))
                         if callable(poll) else self.herder.wait(session_id, state.event_seq, renew=lambda: None))
            if completed is None:
                self.deep_inflight = True
                return
            if completed.session_id != session_id:
                raise FastAgentTerminalError(
                    "Agent Herder returned a result for a different session",
                    session_id=session_id,
                )
        except FastAgentTerminalError as wait_error:
            detail = _bounded_text(
                f"{type(wait_error).__name__}: {wait_error}", 2_000,
            )
            state = self.pending.set_secretary_terminal(
                state.job_id, phase="failed",
                error=denied if access_denied else self._secretary_error(detail),
            )
            self._publish_secretary_terminal(state)
            return
        if access_denied:
            # Even a successful session is not permission to publish forbidden data.
            state = self.pending.set_secretary_terminal(
                state.job_id, phase="failed", error=denied,
            )
        else:
            state = self.pending.set_secretary_terminal(
                state.job_id, phase="completed", result=completed.text,
            )
        self._publish_secretary_terminal(state)

    def poll_secretary_deep_jobs(self) -> bool:
        if self.deep_jobs is None or self.deep_inflight:
            return False
        try:
            lane = self.pending.deep_lane_owner()
            if lane is not None:
                if lane[0] != "web":
                    return False
                get = getattr(self.deep_jobs, "get", None)
                jobs = [get(lane[1])] if callable(get) else [
                    job for job in self.deep_jobs.active(limit=20) if job.get("job_id") == lane[1]]
            else:
                jobs = self.deep_jobs.active(limit=20)
            for job in jobs:
                try:
                    # Intentionally one owned job per pass: the service has one bounded
                    # Fast Agent lane and may never multiply it through a web backlog.
                    self._process_secretary_job(job)
                except SecretaryJobNotOwned as ownership_error:
                    print(json.dumps({
                        "event": "secretary_deep_job_not_owned",
                        "job_id": _single_line(job.get("job_id"), 128),
                        "error": _bounded_text(ownership_error, 500),
                    }), file=sys.stderr, flush=True)
                    continue
                if not self.deep_inflight:
                    print(json.dumps({
                        "event": "secretary_deep_job_processed",
                        "job_id": _single_line(job.get("job_id"), 128),
                        "event_seq": int(job.get("event_seq") or 0),
                    }), flush=True)
                return not self.deep_inflight
            return False
        except Exception as error:
            self.last_failed = True
            print(json.dumps({
                "event": "secretary_deep_job_failed",
                "error": f"{type(error).__name__}: {_bounded_text(error, 1000)}",
            }), file=sys.stderr, flush=True)
            return False
