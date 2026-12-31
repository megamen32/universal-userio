"""Existing dispatcher entry, triage and pending poll behavior."""

from __future__ import annotations

import json
import sys
from datetime import datetime
from typing import Any
from zoneinfo import ZoneInfo

from .agent import AgentHerderFastAgent, FastAgentTerminalError
from .common import (
    NOTICE_ORIGINAL_TEXT_MAX_BYTES, _MAIL_SOURCES, _bounded_text,
    _configured_http_link, _mailbox_identity, _notification, _single_line,
    pilot_pair_guard,
)
from .pending import PendingRequestStore, SecretaryDeepJob
from .secretary import SecretaryMixin
from .userio import (
    KnownNoticeDeliveryUnconfirmed, NoticePlaceHumanRequests, UserIOClaims,
    UserIOSecretaryDeepJobs, UserIOTriage,
)

class Dispatcher(SecretaryMixin):
    def __init__(
        self, claims: UserIOClaims, triage: UserIOTriage,
        noticeplace: NoticePlaceHumanRequests, pending: PendingRequestStore,
        herder: AgentHerderFastAgent, sender: object | None = None,
        deep_jobs: UserIOSecretaryDeepJobs | None = None,
        pair_guard_path: str = "",
    ) -> None:
        self.claims = claims
        self.triage = triage
        self.noticeplace = noticeplace
        self.pending = pending
        self.herder = herder
        # Retained as a constructor compatibility slot for older tests/callers;
        # all user-visible delivery is owned by Notice Place.
        self.sender = sender
        self.deep_jobs = deep_jobs
        self.pair_guard_path = pair_guard_path
        self.last_failed = False
        self.deep_inflight = False

    @staticmethod
    def _triage_payload(result: dict[str, Any]) -> dict[str, Any]:
        nested = result.get("triage")
        return {**result, **nested} if isinstance(nested, dict) else result

    @classmethod
    def _decision(cls, result: dict[str, Any]) -> str:
        source = cls._triage_payload(result)
        return _single_line(
            source.get("decision") or source.get("status") or source.get("action"), 32
        ).lower()

    @staticmethod
    def _card_message(event: dict[str, Any], triage: dict[str, Any]) -> str:
        result = Dispatcher._triage_payload(triage)
        drafts = result.get("drafts") or result.get("reply_drafts") or []
        previews: list[str] = []
        if isinstance(drafts, list):
            for raw in drafts[:2]:
                value = (
                    raw.get("preview") or raw.get("body") or raw.get("text")
                    if isinstance(raw, dict) else raw
                )
                preview = _single_line(value, 320)
                if preview:
                    previews.append(preview)
        source = _single_line(event.get("source"), 80) or "неизвестный канал"
        channel_label = {"telegram":"Telegram", "max":"MAX", "phone":"Звонок", "sms":"SMS",
                         "gmail":"Почта", "email":"Почта"}.get(source.split(":", 1)[0], source)
        sender = _single_line(event.get("sender"), 160) or "отправитель неизвестен"
        is_mail = source.split(":", 1)[0].lower() in _MAIL_SOURCES
        if "decision" in result:
            reason = _single_line(
                result.get("reason_ru") or result.get("reason"), 500
            ) or "Сообщение требует внимания."
            recommended = _single_line(
                result.get("action_summary") or result.get("recommended_action")
                or result.get("next_action"), 500
            ) or "Выберите безопасное действие."
        else:
            # Exhausted triage: UserIO stored no AI payload after repeated failures.
            reason = (
                "ИИ-разбор не завершился после нескольких попыток — "
                "сообщение не было классифицировано."
            )
            recommended = "Посмотри сообщение вручную или нажми «Глубокий разбор»."
        # Legacy mail conversations may span inboxes; use this message's receiver.
        account_ref = _mailbox_identity(event) if is_mail else _single_line(event.get("account_ref"), 256)
        account_label = "Почтовый ящик" if is_mail else "Аккаунт"
        message = (
            f"Новое сообщение: {channel_label} · {sender}\n"
            + (f"{account_label}: {account_ref}\n" if account_ref else "")
            + f"{'Содержание письма' if is_mail else 'Почему важно'}: {reason}\n"
            f"Что сделать: {recommended}"
        )
        if result.get("deadline_at"):
            try:
                deadline = datetime.fromisoformat(str(result["deadline_at"]).replace("Z", "+00:00"))
                if deadline.tzinfo is None:
                    raise ValueError("deadline has no timezone")
                message += "\nСрок: " + deadline.astimezone(ZoneInfo("Europe/Moscow")).strftime("%d.%m.%Y, %H:%M МСК")
            except (TypeError, ValueError):
                message += "\nСрок нужно уточнить в исходном сообщении."
        if previews:
            message += "\n\n" + "\n\n".join(
                f"{index}. {preview}" for index, preview in enumerate(previews, start=1)
            )
        return _notification(event, message)

    @classmethod
    def _notice_content(
        cls, event: dict[str, Any], triage: dict[str, Any],
    ) -> tuple[str, str | None]:
        """Keep AI text separate and hand the exact source to NoticePlace."""
        message = cls._card_message(event, triage)
        original = str(event.get("body") or "")
        if not original:
            return message, None
        if len(original.encode("utf-8")) > NOTICE_ORIGINAL_TEXT_MAX_BYTES:
            link = _single_line(
                event.get("conversation_url") or event.get("url"), 1000
            )
            if link and not link.startswith(("https://", "http://")):
                link = ""
            if not link:
                link = _configured_http_link("USERIO_HERMES_INBOX_URL")
            if link:
                message += (
                    "\n\n⚠️ Исходный текст больше 100 000 байт, поэтому файл не отправлен. "
                    "Полный оригинал сохранён в UserIO без обрезки. "
                    "Откройте диалог в UserIO, чтобы прочитать сообщение полностью."
                )
                message += f"\n{link}"
            else:
                message += "\n\nИсходное сообщение слишком длинное для уведомления."
            return message, None
        return message, original

    @staticmethod
    def _draft_ids(triage: dict[str, Any]) -> tuple[str, str]:
        result = Dispatcher._triage_payload(triage)
        drafts = result.get("drafts") or result.get("reply_drafts") or []
        if not isinstance(drafts, list):
            raise RuntimeError("notify triage has no draft metadata")
        ids = [
            _single_line(raw.get("draft_id") or raw.get("id"), 256)
            for raw in drafts[:2] if isinstance(raw, dict)
        ]
        if any(not draft_id for draft_id in ids):
            raise RuntimeError("notify triage returned an empty draft ID")
        ids.extend([""] * (2 - len(ids)))
        return ids[0], ids[1]

    def _complete_quietly(
        self, claim: dict[str, Any], decision: str, result: dict[str, Any],
    ) -> None:
        payload = self._triage_payload(result)
        detail = _single_line(
            payload.get("detail") or payload.get("reason") or "triage completed", 500
        )
        retryable = payload.get("retryable")
        should_retry = retryable is True or str(retryable).strip().lower() in {"1", "yes", "true"}
        if decision in {"review", "pending"} and should_retry:
            self.last_failed = True
            self.claims.transition(claim, "fail", f"triage={decision}; retryable; {detail}")
            return
        self.claims.transition(claim, "complete", f"triage={decision}; {detail}")


    def poll_pending(self) -> bool:
        worked = False
        for pending in self.pending.list():
            try:
                current = self.noticeplace.get(pending.request_id)
                state = _single_line(current.get("state") or current.get("status"), 32).lower()
                if state == "pending":
                    continue
                if state in {"expired", "cancelled", "canceled"}:
                    self.pending.remove(pending.event_seq)
                    worked = True
                    continue
                if state != "resolved":
                    raise RuntimeError(f"unsupported NoticePlace request state: {state or 'missing'}")
                choice = _single_line(
                    current.get("response_value") or current.get("value"), 128
                ).lower()
                actor = _single_line(
                    current.get("response_actor") or current.get("actor"), 128
                )
                if not actor:
                    raise RuntimeError("resolved NoticePlace request has no authenticated actor")
                if choice in {"send_1", "send_2"}:
                    draft_id = pending.draft_1_id if choice == "send_1" else pending.draft_2_id
                    if not draft_id:
                        raise RuntimeError("pending request has no exact draft ID")
                    self.triage.send(
                        pending.event_seq, pending.request_id, draft_id, actor
                    )
                elif choice == "deep_analysis":
                    if pending.deep_terminal_error:
                        failed_url = (
                            self.herder.session_url(pending.deep_session_id)
                            if pending.deep_session_id else None
                        )
                        self.noticeplace.progress(
                            pending.request_id, "failed",
                            **({"session_url": failed_url} if failed_url else {}),
                            message="Глубокий разбор не завершён. Открой сессию для деталей.",
                        )
                        self._mirror_secretary_progress(
                            pending.event_seq, "failed",
                            session_id=pending.deep_session_id,
                            session_url=failed_url or "",
                            error=self._secretary_error(pending.deep_terminal_error),
                        )
                        self.pending.remove(pending.event_seq)
                        worked = True
                        continue
                    event = self._hydrate_deep_event(
                        pending.event_seq, pending.request_id, actor,
                    )
                    session_id = pending.deep_session_id
                    lane = self.pending.deep_lane_owner()
                    if lane is not None and lane != ("notice", str(pending.event_seq)):
                        continue
                    if self.deep_inflight:
                        continue
                    try:
                        if not session_id:
                            self._claim_matching_secretary_jobs(pending.event_seq)
                            session_id = self.herder.start(event)
                            self.pending.set_deep_session(pending.event_seq, session_id)
                        session_url = self.herder.session_url(session_id)
                        self.noticeplace.progress(
                            pending.request_id, "running", session_url=session_url,
                            message="Сессия создана. Разбор идёт в Agent Herder.",
                        )
                        self._mirror_secretary_progress(
                            pending.event_seq, "running", session_id=session_id,
                            session_url=session_url,
                        )
                        # Persist the first polling deadline even when adopting an
                        # older session after a service restart.
                        self.pending.set_deep_session(pending.event_seq, session_id)
                        active = next(row for row in self.pending.list() if row.event_seq == pending.event_seq)
                        poll = getattr(self.herder, "poll", None)
                        result = (poll(session_id, pending.event_seq, started_at=active.deep_started_at)
                                  if callable(poll) else self.herder.wait(session_id, pending.event_seq, renew=lambda: None))
                        if result is None:
                            self.deep_inflight = True
                            continue
                    except FastAgentTerminalError as error:
                        failed_session_id = session_id or error.session_id
                        self.pending.set_deep_terminal(
                            pending.event_seq, session_id=failed_session_id,
                            error_code=type(error).__name__,
                        )
                        failed_url = (
                            self.herder.session_url(failed_session_id)
                            if failed_session_id else None
                        )
                        self.noticeplace.progress(
                            pending.request_id, "failed",
                            **({"session_url": failed_url} if failed_url else {}),
                            message="Глубокий разбор не завершён. Открой сессию для деталей.",
                        )
                        self._mirror_secretary_progress(
                            pending.event_seq, "failed", session_id=failed_session_id,
                            session_url=failed_url or "",
                            error=self._secretary_error(f"{type(error).__name__}: {error}"),
                        )
                        self.pending.remove(pending.event_seq)
                        print(json.dumps({
                            "event": "deep_analysis_failed",
                            "event_seq": pending.event_seq,
                            "error": f"{type(error).__name__}: {_bounded_text(error, 500)}",
                        }), file=sys.stderr, flush=True)
                        worked = True
                        continue
                    self.noticeplace.progress(
                        pending.request_id, "completed", session_url=session_url,
                        message=_bounded_text(_notification(event, result.text), 1400),
                    )
                    self._mirror_secretary_progress(
                        pending.event_seq, "completed", session_id=session_id,
                        session_url=session_url, result=result.text,
                    )
                elif choice == "not_important":
                    legacy_terminal_review = (
                        not pending.resolution_mode
                        and not pending.draft_1_id and not pending.draft_2_id
                        and "completed triage not found" in pending.last_error.casefold()
                    )
                    if pending.resolution_mode != "review" and not legacy_terminal_review:
                        self.triage.feedback(
                            pending.event_seq, pending.request_id, "not_important", actor
                        )
                else:
                    raise RuntimeError(f"unsupported NoticePlace choice: {choice or 'missing'}")
                self.pending.remove(pending.event_seq)
                print(json.dumps({
                    "event": "human_choice_completed", "event_seq": pending.event_seq,
                    "choice": choice,
                }), flush=True)
                worked = True
            except Exception as error:
                detail = f"{type(error).__name__}: {_bounded_text(error, 1000)}"
                uncertain = "uncertain" in detail.casefold()
                policy_revoked = any(reason in detail.casefold() for reason in (
                    "workspace policy no longer allows", "workspace_policy_denied", "chat_read_only_token",
                    "chat_or_account_outside_token_scope", "account_outside_credential_scope"))
                terminal = uncertain or policy_revoked
                self.pending.record_failure(
                    pending.event_seq, detail, terminal=terminal,
                )
                self.last_failed = True
                print(json.dumps({
                    "event": "human_choice_failed", "event_seq": pending.event_seq,
                    "terminal": terminal, "error": detail,
                }), file=sys.stderr, flush=True)
        return worked

    def run_once(self) -> bool:
        self.last_failed = False
        self.deep_inflight = False
        # Poll the durable owner first. With no local owner, adopt a remote
        # running web session before starting a NoticePlace job.
        lane = self.pending.deep_lane_owner()
        if lane is not None and lane[0] == "notice":
            worked = self.poll_pending()
            worked = self.poll_secretary_deep_jobs() or worked
        else:
            worked = self.poll_secretary_deep_jobs()
            worked = self.poll_pending() or worked
        leased = self.claims.claim()
        if leased is None:
            return worked
        claim = leased["claim"]
        event = leased["event"]
        seq = int(claim["event_seq"])
        print(json.dumps({"event": "claimed", "event_seq": seq, "worker": self.claims.worker_id}), flush=True)
        try:
            event = dict(event)
            purpose = pilot_pair_guard(event, self.pair_guard_path)
            if purpose:
                self.claims.transition(claim, "complete", f"temporary exact-pair exclusion: {purpose}")
                print(json.dumps({"event": "pilot_pair_ignored", "event_seq": seq,
                                  "purpose": purpose}), flush=True)
                return True
            request_id = f"userio-{seq}"
            check = self.triage.preflight(seq)
            if not check.get("needed"):
                self.claims.transition(claim, "complete", f"automatic skip: {check.get('reason', 'not_needed')}")
                return True
            result = self.triage.start(seq, request_id)
            decision = self._decision(result)
            payload = self._triage_payload(result)
            retryable = payload.get("retryable")
            should_retry = retryable is True or str(retryable).strip().lower() in {"1", "yes", "true"}
            if decision in {"silent", "pending"} or (decision == "review" and should_retry):
                self._complete_quietly(claim, decision, result)
                print(json.dumps({
                    "event": "triage_retry" if self.last_failed else "triage_completed",
                    "event_seq": seq, "decision": decision,
                }), flush=True)
                return True
            if decision not in {"notify", "review"}:
                raise RuntimeError(f"unsupported UserIO triage decision: {decision or 'missing'}")
            check = self.triage.preflight(seq)
            if not check.get("needed"):
                self.claims.transition(claim, "complete", f"notification suppressed: {check.get('reason', 'not_needed')}")
                return True
            message, original_text = self._notice_content(event, result)
            batch = event.get("batch_messages") or []
            if len(batch) > 1:
                message = f"Разбор {len(batch)} сообщений за последние 5 минут.\n\n" + message
                original_text = "\n\n".join(
                    f"[{item['message_id']}] {item['sender']}\n{item['body']}" for item in batch
                )
                if len(original_text.encode("utf-8")) > NOTICE_ORIGINAL_TEXT_MAX_BYTES:
                    original_text = original_text.encode("utf-8")[:NOTICE_ORIGINAL_TEXT_MAX_BYTES].decode("utf-8", "ignore")
            draft_ids = self._draft_ids(result)
            self.noticeplace.create_or_get(
                request_id, message, draft_ids, original_text=original_text,
            )
            self.pending.add(seq, request_id, draft_ids, decision)
            self.claims.transition(
                claim, "complete", f"triage={decision}; request_id={request_id}; Telegram card durable",
            )
            print(json.dumps({
                "event": "triage_notified", "event_seq": seq, "request_id": request_id,
                "decision": decision,
            }), flush=True)
            return True
        except KnownNoticeDeliveryUnconfirmed as error:
            self.last_failed = True
            detail = (
                "UNCONFIRMED: карточка Notice Place создана, но доставка в Telegram "
                "не подтверждена; автоматический повтор запрещён, нужна ручная сверка; "
                f"request_id={error.request_id}; {_single_line(error, 300)}"
            )
            try:
                self.pending.add(seq, request_id, draft_ids, decision)
                self.pending.record_failure(seq, detail, terminal=True)
                self.claims.transition(claim, "complete", detail)
            except Exception as quarantine_error:
                fallback = (
                    f"{detail}; quarantine_failed={type(quarantine_error).__name__}: "
                    f"{_bounded_text(quarantine_error, 300)}"
                )
                self.claims.transition(claim, "fail", fallback)
            print(json.dumps({
                "event": "notice_delivery_unconfirmed", "event_seq": seq,
                "request_id": error.request_id, "error": detail,
            }), file=sys.stderr, flush=True)
            return True
        except Exception as error:
            self.last_failed = True
            detail = f"{type(error).__name__}: {_bounded_text(error, 1000)}"
            try:
                self.claims.transition(claim, "fail", detail)
            except Exception as transition_error:
                print(json.dumps({
                    "event": "claim_transition_failed", "event_seq": seq,
                    "error": f"{type(transition_error).__name__}: {_bounded_text(transition_error, 500)}",
                }), file=sys.stderr, flush=True)
            print(json.dumps({"event": "failed", "event_seq": seq, "error": detail}), file=sys.stderr, flush=True)
            return True
