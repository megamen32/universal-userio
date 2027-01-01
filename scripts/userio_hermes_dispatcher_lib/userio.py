"""Existing UserIO and NoticePlace client contracts."""

from __future__ import annotations

import time
import urllib.error
import urllib.parse
from typing import Any

from .common import JsonHttp, JsonHttpError, NOTICE_ORIGINAL_TEXT_MAX_BYTES, _bounded_text, _single_line

class UserIOClaims:
    def __init__(
        self, http: JsonHttp, worker_id: str, lease_seconds: int, after: int = 0,
    ) -> None:
        self.http = http
        self.worker_id = worker_id
        self.lease_seconds = lease_seconds
        self.after = after

    def claim(self) -> dict[str, Any] | None:
        result = self.http.request("POST", "/v1/workspace/claims", {
            "worker_id": self.worker_id, "lease_seconds": self.lease_seconds,
            "after": self.after,
        })
        return result if result.get("claimed") is True else None

    def transition(self, claim: dict[str, Any], action: str, detail: str = "") -> dict[str, Any]:
        event_seq = int(claim["event_seq"])
        payload: dict[str, Any] = {
            "worker_id": self.worker_id, "lease_token": str(claim["lease_token"]),
        }
        if action == "renew":
            payload["lease_seconds"] = self.lease_seconds
        elif detail:
            payload["detail"] = detail[:2000]
        return self.http.request(
            "POST", f"/v1/workspace/claims/{event_seq}/{action}", payload,
        )

class UserIOTriage:
    """Small authenticated surface for the durable UserIO triage state machine."""

    def __init__(self, http: JsonHttp) -> None:
        self.http = http

    @staticmethod
    def _require_success(result: dict[str, Any], action: str) -> dict[str, Any]:
        if result.get("ok") is False or result.get("error"):
            detail = _single_line(result.get("error") or f"{action} failed", 500)
            raise RuntimeError(f"UserIO triage {action} failed: {detail}")
        return result

    def preflight(self, event_seq: int) -> dict[str, Any]:
        return self._require_success(self.http.request(
            "GET", f"/v1/workspace/preflight/{event_seq}"), "preflight")

    def start(self, event_seq: int, request_id: str) -> dict[str, Any]:
        return self._require_success(self.http.request("POST", "/v1/workspace/triage", {
            "event_seq": event_seq, "request_id": request_id, "max_drafts": 2,
        }), "start")

    def send(
        self, event_seq: int, request_id: str, draft_id: str, actor: str,
    ) -> dict[str, Any]:
        return self._require_success(self.http.request(
            "POST", f"/v1/workspace/triage/{event_seq}/send",
            {
                "request_id": request_id, "draft_id": draft_id,
                "actor": actor, "confirm": True,
            },
        ), "send")

    def deep(self, event_seq: int, request_id: str, actor: str) -> dict[str, Any]:
        return self._require_success(self.http.request(
            "POST", f"/v1/workspace/triage/{event_seq}/deep",
            {"request_id": request_id, "actor": actor},
        ), "deep")

    def feedback(
        self, event_seq: int, request_id: str, label: str, actor: str,
    ) -> dict[str, Any]:
        return self._require_success(self.http.request(
            "POST", f"/v1/workspace/triage/{event_seq}/feedback",
            {"request_id": request_id, "label": label, "actor": actor},
        ), "feedback")


class UserIOSecretaryDeepJobs:
    """Authenticated durable queue used by the secretary in the UserIO web UI."""

    def __init__(self, http: JsonHttp) -> None:
        self.http = http

    def list(self, status: str, limit: int = 20) -> list[dict[str, Any]]:
        query = urllib.parse.urlencode({"status": status, "limit": limit})
        result = self.http.request(
            "GET", f"/v1/workspace/secretary/deep-jobs?{query}",
        )
        jobs = result.get("jobs")
        if not isinstance(jobs, list) or not all(isinstance(job, dict) for job in jobs):
            raise RuntimeError("UserIO secretary deep-job response is invalid")
        return jobs

    def active(self, limit: int = 20) -> list[dict[str, Any]]:
        """Resume admitted work before taking new work, preserving serialization."""
        jobs: list[dict[str, Any]] = []
        seen: set[str] = set()
        for status in ("running", "accepted"):
            for job in self.list(status, limit=limit):
                job_id = _single_line(job.get("job_id"), 128)
                if not job_id or job_id in seen:
                    continue
                seen.add(job_id)
                jobs.append(job)
                if len(jobs) >= limit:
                    return jobs
        return jobs

    def get(self, job_id: str) -> dict[str, Any]:
        encoded = urllib.parse.quote(job_id, safe="")
        response = self.http.request("GET", f"/v1/workspace/secretary/deep-jobs/{encoded}")
        job = response.get("job")
        if not isinstance(job, dict) or job.get("job_id") != job_id:
            raise RuntimeError("UserIO secretary deep-job identity was not confirmed")
        return job

    def progress(
        self, job_id: str, phase: str, *, worker_id: str,
        session_id: str = "", session_url: str = "", result: str = "",
        error: str = "",
    ) -> dict[str, Any]:
        encoded = urllib.parse.quote(job_id, safe="")
        payload = {"phase": phase, "worker_id": worker_id}
        for key, value in (
            ("session_id", session_id), ("session_url", session_url),
            ("result", result), ("error", error),
        ):
            if value:
                payload[key] = value
        response = self.http.request(
            "POST", f"/v1/workspace/secretary/deep-jobs/{encoded}/progress", payload,
        )
        confirmed = response.get("job")
        if response.get("ok") is False or not isinstance(confirmed, dict):
            raise RuntimeError("UserIO secretary deep-job progress was not confirmed")
        if _single_line(confirmed.get("job_id"), 128) != job_id:
            raise RuntimeError("UserIO secretary deep-job identity was not confirmed")
        if _single_line(confirmed.get("status"), 32) != phase:
            raise RuntimeError("UserIO secretary deep-job phase was not confirmed")
        if _single_line(confirmed.get("worker_id"), 128) != worker_id:
            raise RuntimeError("UserIO secretary deep-job worker was not confirmed")
        for key, expected, limit in (
            ("session_id", session_id, 512), ("session_url", session_url, 1000),
            ("result", result, 20_000), ("error", error, 2_000),
        ):
            if expected and _bounded_text(confirmed.get(key), limit) != _bounded_text(expected, limit):
                raise RuntimeError(f"UserIO secretary deep-job {key} was not confirmed")
        return response

    def claim(self, job_id: str, worker_id: str) -> dict[str, Any]:
        response = self.progress(
            job_id, "accepted", worker_id=worker_id,
        )
        job = response["job"]
        if _single_line(job.get("worker_id"), 128) != worker_id:
            raise RuntimeError("UserIO secretary deep-job claim was not bound to this worker")
        return job


class NoticePlaceHumanRequests:
    """Create once, read many HumanRequests through NoticePlace."""

    def __init__(
        self, http: JsonHttp, *, project: str, recipient: str,
        expires_seconds: int = 86_400,
    ) -> None:
        self.http = http
        self.project = project
        self.recipient = recipient
        self.expires_seconds = max(300, min(int(expires_seconds), 604_800))

    @staticmethod
    def _durable_telegram_receipt(
        result: dict[str, Any], *, require_card_receipt: bool = False,
    ) -> bool:
        receipt = result.get("telegram") or result.get("delivery") or result.get("receipt")
        document_state = str(result.get("telegram_document_state") or "").lower()
        document_message_id = result.get("telegram_document_message_id")
        document_required = result.get("telegram_document_required") is True
        if document_required:
            if (
                document_state != "sent"
                or isinstance(document_message_id, bool)
                or not isinstance(document_message_id, int)
                or document_message_id <= 0
            ):
                return False
        if document_state in {"sending", "uncertain"}:
            return False
        if document_state == "sent" and not document_message_id:
            return False
        if isinstance(receipt, dict) and str(receipt.get("status") or "").lower() in {
            "sending", "uncertain",
        }:
            return False
        if result.get("state") == "resolved" and not require_card_receipt:
            return True
        telegram_message_id = result.get("telegram_message_id")
        if (
            not isinstance(telegram_message_id, bool)
            and isinstance(telegram_message_id, int)
            and telegram_message_id > 0
        ):
            return True
        if not isinstance(receipt, dict):
            return False
        status = str(receipt.get("status") or "").lower()
        message_id = receipt.get("message_id")
        return (
            not isinstance(message_id, bool)
            and isinstance(message_id, int)
            and message_id > 0
            and status in {"sent", "accepted", "delivered"}
        )

    @staticmethod
    def _original_contract_matches(
        result: dict[str, Any], original_text: str | None,
    ) -> bool:
        if original_text is None:
            return True
        return (
            result.get("original_text") == original_text
            and type(result.get("telegram_document_required")) is bool
        )

    def get(self, request_id: str) -> dict[str, Any]:
        encoded = urllib.parse.quote(request_id, safe="")
        result = self.http.request("GET", f"/v1/human-requests/{encoded}")
        nested = result.get("request")
        return {**nested, **result} if isinstance(nested, dict) else result

    def progress(
        self, request_id: str, phase: str, *,
        session_url: str | None = None, message: str | None = None,
    ) -> dict[str, Any]:
        encoded = urllib.parse.quote(request_id, safe="")
        payload: dict[str, Any] = {"phase": phase}
        if session_url is not None:
            payload["session_url"] = session_url
        if message is not None:
            payload["message"] = message
        return self.http.request(
            "POST", f"/v1/human-requests/{encoded}/progress", payload,
        )

    def create_or_get(
        self, request_id: str, message: str, draft_ids: tuple[str, str],
        *, original_text: str | None = None,
    ) -> dict[str, Any]:
        try:
            existing = self.get(request_id)
        except JsonHttpError as error:
            if error.status not in {400, 404} or "not found" not in str(error).lower():
                raise
        else:
            if not self._original_contract_matches(existing, original_text):
                raise KnownNoticeDeliveryUnconfirmed(
                    request_id, existing, "existing request ignored original text contract",
                )
            if not self._durable_telegram_receipt(
                existing, require_card_receipt=original_text is not None,
            ):
                raise KnownNoticeDeliveryUnconfirmed(
                    request_id, existing, "existing request has no durable Telegram receipt",
                )
            return existing
        choices = []
        if draft_ids[0]:
            choices.append({"label": "Отправить 1", "value": "send_1"})
        if draft_ids[1]:
            choices.append({"label": "Отправить 2", "value": "send_2"})
        choices.extend([
            {"label": "Глубокий разбор", "value": "deep_analysis"},
            {"label": "Неважно", "value": "not_important"},
        ])
        payload = {
            "schema": "ask_human.request.v1",
            "request_id": request_id,
            "project": self.project,
            "recipient": self.recipient,
            "mode": "choice",
            "message": message,
            "choices": choices,
            "expires_at": time.time() + self.expires_seconds,
        }
        if original_text is not None:
            encoded_original = original_text.encode("utf-8")
            if not original_text or len(encoded_original) > NOTICE_ORIGINAL_TEXT_MAX_BYTES:
                raise RuntimeError(
                    "original incoming text must be non-empty and at most "
                    f"{NOTICE_ORIGINAL_TEXT_MAX_BYTES} UTF-8 bytes"
                )
            payload["original_text"] = original_text
        try:
            created = self.http.request(
                "POST", "/v1/human-requests", payload,
                headers={"Idempotency-Key": f"human-request:{request_id}"},
            )
        except JsonHttpError as error:
            if error.status not in {400, 409}:
                raise
            try:
                created = self.get(request_id)
            except JsonHttpError as lookup_error:
                if lookup_error.status == 404:
                    raise error from lookup_error
                raise
        if not self._original_contract_matches(created, original_text):
            raise KnownNoticeDeliveryUnconfirmed(
                request_id, created, "created request ignored original text contract",
            )
        if not self._durable_telegram_receipt(
            created, require_card_receipt=original_text is not None,
        ):
            raise KnownNoticeDeliveryUnconfirmed(
                request_id, created, "created request has no durable Telegram receipt",
            )
        return created


class KnownNoticeDeliveryUnconfirmed(RuntimeError):
    """A HumanRequest exists, but its Telegram delivery must not be retried."""

    def __init__(self, request_id: str, receipt: dict[str, Any], reason: str) -> None:
        super().__init__(reason)
        self.request_id = request_id
        self.receipt = receipt
