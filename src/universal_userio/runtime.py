"""Deployment-owned runtime; tokens are resolved locally and never entered through HTTP."""

from __future__ import annotations

import json
import logging
import os
import re
import stat
import subprocess
import sys
import threading
import time
from collections.abc import Callable, Mapping
from http.server import ThreadingHTTPServer
from pathlib import Path
from types import MappingProxyType
from typing import Any

from .adapters import ChatGPTWebOutbox, DirectProviderOutbox, HimalayaGmailOutbox
from .channels.sms_gateway import AndroidSmsGatewayClient
from .channels.whatsapp import WhatsAppBridgeClient
from .native_fast_agent import FastAgentDraftGenerator
from .channels.live_telegram import live_telegram_outbox_from_env
from .graceful_stop import InFlight, install_stop_signals
from .draft_notifications import TelegramDraftApprovalNotifier
from .delivery_reconciliation import TelegramDeliveryReconciliationWorker
from .http_api import handler
from .service import UserIOService
from .store import SQLiteUserIOStore


_COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
_UNVERIFIED_IDENTITY = MappingProxyType(
    {
        "schema_version": 1,
        "commit": None,
        "manifest_sha256": None,
        "verified": False,
    }
)


_READ_FILE = """import sys
total = 0
try:
    with open(sys.argv[1], 'rb', buffering=0) as stream:
        while chunk := stream.read(1024 * 1024):
            total += len(chunk)
except OSError as error:
    sys.exit(str(error))
print(total)
"""


class DatabaseWarmup:
    """Read the SQLite database and WAL without taking the store lock."""

    def __init__(self, path: str | Path, *, logger=None, record: Callable[[int], None] | None = None) -> None:
        self._path = Path(path)
        self._logger = logger or logging.getLogger(__name__)
        self._record = record
        self._stop = threading.Event()
        self._thread = threading.Thread(
            target=self._run,
            name="userio-database-warmup",
            daemon=True,
        )

    def start(self) -> "DatabaseWarmup":
        self._thread.start()
        return self

    def join(self, timeout: float | None = None) -> None:
        self._thread.join(timeout)

    def is_alive(self) -> bool:
        return self._thread.is_alive()

    def close(self) -> None:
        self._stop.set()
        self._thread.join(timeout=2)

    def _read(self, path: Path) -> int:
        # Never open the database here: closing any descriptor of it drops all POSIX locks
        # of this process, and another process may then delete the WAL still in use.
        with subprocess.Popen(
            [sys.executable, "-I", "-c", _READ_FILE, str(path)],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as reader:
            while True:
                try:
                    out, error = reader.communicate(timeout=0.2)
                    break
                except subprocess.TimeoutExpired:
                    if self._stop.is_set():
                        reader.kill()
        if reader.returncode == 0:
            return int(out)
        if not self._stop.is_set():
            self._logger.warning("userio database warmup skipped %s: %s", path, error.strip()[-200:])
        return 0

    def _run(self) -> None:
        started = time.monotonic()
        total = 0
        for path in (self._path, Path(str(self._path) + "-wal")):
            if self._stop.is_set():
                break
            total += self._read(path)
        elapsed = time.monotonic() - started
        self._logger.info(
            "userio database warmup complete: bytes=%d seconds=%.3f",
            total,
            elapsed,
        )
        if self._record is not None:
            self._record(total)


def start_database_warmup(
    path: str | Path,
    *,
    logger=None,
    record: Callable[[int], None] | None = None,
) -> DatabaseWarmup:
    return DatabaseWarmup(path, logger=logger, record=record).start()


# REMOVE_AFTER 2027-02-14: retire this Python retention timer once the Rust supervisor
# owns one monotonic bounded sweep and the canonical store retention port is ready.
# Never run two sweepers or change retained user data as part of the language cutover.
class SummaryCacheMaintenance:
    """Bounded periodic retention sweep driven by HTTPServer.service_actions."""

    def __init__(
        self, callback: Callable[[], int], *, interval_seconds: float = 3600,
        clock: Callable[[], float] = time.monotonic,
    ) -> None:
        self._callback = callback
        self._interval = max(60.0, min(float(interval_seconds), 86_400.0))
        self._clock = clock
        self._next_run = clock() + self._interval

    def run_if_due(self) -> int:
        now = self._clock()
        if now < self._next_run:
            return 0
        self._next_run = now + self._interval
        return self._callback()


def load_runtime_identity(path: str | Path) -> Mapping[str, Any]:
    """Load a strict, public release identity without consulting runtime Git state."""

    release_path = Path(path)
    try:
        file_stat = release_path.lstat()
        if not stat.S_ISREG(file_stat.st_mode) or stat.S_IMODE(file_stat.st_mode) != 0o644:
            return _UNVERIFIED_IDENTITY
        if file_stat.st_size > 4_096:
            return _UNVERIFIED_IDENTITY
        payload = json.loads(release_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return _UNVERIFIED_IDENTITY
    if not isinstance(payload, dict) or set(payload) != {
        "schema_version",
        "commit",
        "manifest_sha256",
    }:
        return _UNVERIFIED_IDENTITY
    if payload["schema_version"] != 1 or isinstance(payload["schema_version"], bool):
        return _UNVERIFIED_IDENTITY
    commit = payload["commit"]
    manifest_sha256 = payload["manifest_sha256"]
    if not isinstance(commit, str) or not _COMMIT_RE.fullmatch(commit):
        return _UNVERIFIED_IDENTITY
    if not isinstance(manifest_sha256, str) or not _SHA256_RE.fullmatch(manifest_sha256):
        return _UNVERIFIED_IDENTITY
    return MappingProxyType(
        {
            "schema_version": 1,
            "commit": commit,
            "manifest_sha256": manifest_sha256,
            "verified": True,
        }
    )


def _required(environment: Mapping[str, str], name: str) -> str:
    value = environment.get(name, "").strip()
    if not value:
        raise ValueError(f"{name} is required")
    return value



def seed_owner_from_file(store: SQLiteUserIOStore, path: str | Path) -> bool:
    """Apply the private owner seed without returning or logging either secret."""
    seed_path = Path(path)
    if not seed_path.is_file():
        return False
    values: dict[str, str] = {}
    for raw_line in seed_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        if key.strip() in {"USERIO_SEED_USERNAME", "USERIO_SEED_PASSWORD"}:
            values[key.strip()] = value.strip()
    username = values.get("USERIO_SEED_USERNAME", "")
    password = values.get("USERIO_SEED_PASSWORD", "")
    if not username or not password:
        raise ValueError("owner seed requires USERIO_SEED_USERNAME and USERIO_SEED_PASSWORD")
    store.seed_owner(username, password)
    return True


def enroll_configured_legacy_accounts(
    store: SQLiteUserIOStore,
    environment: Mapping[str, str],
    *,
    sms_gateway: object | None,
) -> None:
    """Enroll only the unambiguous built-in accounts before conversation binding."""
    if sms_gateway is not None:
        user_id = environment.get("USERIO_SMS_USER_ID", store.default_user_id).strip()
        store.enroll_legacy_default_account(
            provider="sms", display_name="SMS · устройство по умолчанию",
            credential_ref="sms-native:default", user_id=user_id,
        )

    session_file = environment.get("USERIO_CHATGPT_SESSION_FILE", "").strip()
    if session_file:
        user_id = environment.get("USERIO_CHATGPT_USER_ID", store.default_user_id).strip()
        store.enroll_legacy_default_account(
            provider="chatgpt", display_name="ChatGPT · сессия по умолчанию",
            credential_ref="chatgpt-session:" + session_file, user_id=user_id,
        )


def telegram_outbox_from_env(environment: Mapping[str, str], *, store=None):
    """Prefer the telegram-qr connector HTTP outbox; fall back to in-process Telethon."""
    qr_url = environment.get("USERIO_TELEGRAM_QR_URL", "").strip()
    if qr_url:
        from .adapters import TelegramQrHttpOutbox

        token = environment.get("USERIO_TELEGRAM_QR_TOKEN", "").strip() or environment.get("USERIO_API_TOKEN", "")
        from .rust_core_binding import (
            native_telegram_source_reply_sender_for, native_telegram_reconcile_for, store_read_evaluator,
        )
        evaluator = store_read_evaluator(store)
        return TelegramQrHttpOutbox(qr_url, token,
            native_source_reply_sender=native_telegram_source_reply_sender_for(evaluator),
            native_reconcile=native_telegram_reconcile_for(evaluator))
    return live_telegram_outbox_from_env(environment)


def build_service(environment: Mapping[str, str] | None = None) -> UserIOService:
    environment = os.environ if environment is None else environment
    store = SQLiteUserIOStore(_required(environment, "USERIO_DB_PATH"))
    seed_owner_from_file(store, environment.get("USERIO_OWNER_SEED_FILE", ".env.owner-seed"))
    generator = FastAgentDraftGenerator(
        endpoint=_required(environment, "USERIO_AI_ENDPOINT"),
        token=_required(environment, "USERIO_AI_TOKEN"),
        model=_required(environment, "USERIO_AI_MODEL"),
        image_model=environment.get("USERIO_AI_IMAGE_MODEL", "MiniMax-M3.1-Flash").strip() or "MiniMax-M3.1-Flash",
        summary_model=environment.get("USERIO_AI_SUMMARY_MODEL", "").strip() or None,
    )
    sms_url, sms_token = environment.get("USERIO_SMS_GATEWAY_URL", "").strip(), environment.get("USERIO_SMS_GATEWAY_TOKEN", "").strip()
    if bool(sms_url) != bool(sms_token):
        raise ValueError("USERIO_SMS_GATEWAY_URL and USERIO_SMS_GATEWAY_TOKEN must be set together")
    from .rust_core_binding import (
        native_sms_original_status_reader_for, native_whatsapp_original_status_reader_for,
        native_sms_text_sender_for, native_whatsapp_text_sender_for, store_read_evaluator,
    )
    gateway = (AndroidSmsGatewayClient(sms_url, sms_token,
        original_status_reader=native_sms_original_status_reader_for(store_read_evaluator(store)),
        native_sender=native_sms_text_sender_for(store_read_evaluator(store)))
        if sms_url else None)
    enroll_configured_legacy_accounts(store, environment, sms_gateway=gateway)
    sms_user_id = environment.get("USERIO_SMS_USER_ID", store.default_user_id).strip()
    sms_manual_approve = environment.get("USERIO_SMS_MANUAL_APPROVE_ONLY", "").strip().lower() in {"1", "true", "yes", "on"}
    max_client = None
    max_token = environment.get("USERIO_MAX_TOKEN", "").strip()
    if max_token:
        from .channels.max_client import MaxClient

        max_socks = environment.get("USERIO_MAX_SOCKS", "").strip()
        max_socks_host, max_socks_port = "", 0
        if max_socks:
            host, _, port = max_socks.rpartition(":")
            max_socks_host, max_socks_port = host, int(port or 1080)
        max_client = MaxClient(
            max_token, environment.get("USERIO_MAX_DEVICE_ID", "").strip(),
            socks_host=max_socks_host, socks_port=max_socks_port,
        )
    telegram_outbox = telegram_outbox_from_env(environment, store=store)
    whatsapp_bridge_url = environment.get("USERIO_WHATSAPP_BRIDGE_URL", "").strip()
    whatsapp_outbox = (WhatsAppBridgeClient(whatsapp_bridge_url,
        original_status_reader=native_whatsapp_original_status_reader_for(store_read_evaluator(store)),
        original_text_sender=native_whatsapp_text_sender_for(store_read_evaluator(store)))
        if whatsapp_bridge_url else None)
    notify_chat = environment.get("USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT", "").strip()
    notify_chat_id = environment.get("USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT_ID", "").strip()
    notify_account_ref = environment.get("USERIO_DRAFT_NOTIFY_TELEGRAM_ACCOUNT_REF", "").strip()
    notify_values = (notify_chat, notify_chat_id, notify_account_ref)
    if any(notify_values) and not all(notify_values):
        raise ValueError(
            "USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT, USERIO_DRAFT_NOTIFY_TELEGRAM_CHAT_ID and "
            "USERIO_DRAFT_NOTIFY_TELEGRAM_ACCOUNT_REF must be set together"
        )
    draft_notifier = None
    if all(notify_values):
        draft_notifier = TelegramDraftApprovalNotifier(
            telegram_outbox, owner_user_id=store.owner().user_id,
            chat=notify_chat, chat_id=notify_chat_id, account_ref=notify_account_ref,
        )
    demo_outbox = None
    if demo_user := environment.get('USERIO_AIRLOCK_DEMO_USER_ID', '').strip():
        from .demo_outbound import DemoOutbound
        demo_outbox = DemoOutbound(
            user_id=demo_user,
            bot_token_file=environment.get('USERIO_AIRLOCK_DEMO_BOT_TOKEN_FILE', '').strip(),
        )
    service = UserIOService(
        store, generator, DirectProviderOutbox(), sms_gateway=gateway,
        sms_user_id=sms_user_id, sms_route_id=environment.get("USERIO_SMS_ROUTE_ID", "sms").strip() or "sms",
        sms_manual_approve=sms_manual_approve,
        max_client=max_client,
        max_user_id=environment.get("USERIO_MAX_USER_ID", store.default_user_id).strip() or store.default_user_id,
        max_route_id=environment.get("USERIO_MAX_ROUTE_ID", "max").strip() or "max",
        max_manual_approve=environment.get("USERIO_MAX_MANUAL_APPROVE_ONLY", "").strip().lower() in {"1", "true", "yes", "on"},
        gmail_outbox=HimalayaGmailOutbox(),
        chatgpt_outbox=ChatGPTWebOutbox(),
        telegram_outbox=telegram_outbox, whatsapp_outbox=whatsapp_outbox,
        draft_notifier=draft_notifier,
        demo_outbox=demo_outbox,
        draft_notification_delay_seconds=float(
            environment.get("USERIO_DRAFT_NOTIFY_DELAY_SECONDS", "5") or "5"
        ),
    )
    from .messenger_email import GmailMessengerProvider
    from .channels.gmail import himalaya_mailbox_addresses
    from email.utils import parseaddr
    mail_accounts=[a for a in store.accounts() if a['provider']=='gmail' and a['enabled']
                   and str(a['credential_ref']).startswith('himalaya:')]
    addresses=himalaya_mailbox_addresses('/home/roomhacker/.config/himalaya/config.toml',
        tuple(a['credential_ref'].removeprefix('himalaya:') for a in mail_accounts)) if mail_accounts else {}
    for account in mail_accounts:
        alias=account['credential_ref'].removeprefix('himalaya:')
        if addresses.get(alias) and parseaddr(account['display_name'])[1]==addresses[alias]:
            service.messenger_providers[account['id']]=GmailMessengerProvider(service,account,store.default_user_id)
    # Telegram accounts always resolve through their telegram-qr credential_ref
    # and the shared GramJS session owner. A second provider must not silently
    # replace an account's direct session with an HTTP relay.
    service.telegram_call_relays = telegram_call_relays_from_env(environment, store.default_user_id)
    # The HTTP runtime owns the retry worker. Service construction also
    # serves stdio and other read paths, which must not start a consumer.
    return service


def telegram_call_relays_from_env(environment, owner):
    # Do not revive the messaging relay or take ownership of a Telegram session.
    from .telegram_call_relay import DEFAULT_CONTROL_SOCKET, TelegramCallRelay
    from .telegram_calls import _valid_destination

    base_url = environment.get('USERIO_TELEGRAM_CALL_RELAY_URL', '').strip()
    token_file = environment.get('USERIO_TELEGRAM_CALL_RELAY_TOKEN_FILE', '').strip()
    if not base_url and not token_file:
        return {}
    account_ref = environment.get('USERIO_TELEGRAM_NOTICE_ACCOUNT')
    target = environment.get('USERIO_TELEGRAM_NOTICE_TARGET')
    try:
        if not _valid_destination(account_ref, target) or not base_url or not token_file:
            raise ValueError('incomplete call relay binding')
        relay = TelegramCallRelay(account_ref=account_ref, target=target, authorized_user=owner,
                                  base_url=base_url, token_file=token_file, control_socket=environment.get(
                                      'USERIO_TELEGRAM_CALL_CONTROL_SOCKET', DEFAULT_CONTROL_SOCKET))
    except ValueError:
        logging.getLogger(__name__).warning('Telegram call relay disabled: invalid call route configuration')
        return {}
    return {account_ref: relay}


def main() -> None:
    environment = os.environ
    database_warmup = start_database_warmup(_required(environment, "USERIO_DB_PATH"))
    service = build_service(environment)
    token = _required(environment, "USERIO_API_TOKEN")
    runtime_identity = load_runtime_identity(
        environment.get("USERIO_RELEASE_FILE", "/opt/universal-userio/.userio-release.json")
    )
    maintenance = SummaryCacheMaintenance(
        service._store.maintain_conversation_summaries,
        interval_seconds=float(
            environment.get("USERIO_SUMMARY_MAINTENANCE_SECONDS", "3600") or "3600"
        ),
    )

    inflight = InFlight()
    from .inbound_connector import _voice_retry_queue
    voice_retries = _voice_retry_queue(service)
    voice_retries.start_background()

    class UserIOHTTPServer(ThreadingHTTPServer):
        # The socketserver default listen backlog is 5. Under a burst of
        # internal sync/MCP connections the acceptor cannot drain it fast
        # enough, the kernel drops SYNs, and clients see connect timeouts
        # (curl 28) even though the process is alive. Let bursts queue instead.
        request_queue_size = 128

        def process_request_thread(self, request, client_address) -> None:
            with inflight.track():
                super().process_request_thread(request, client_address)

        def service_actions(self) -> None:
            maintenance.run_if_due()
            self.RequestHandlerClass.max_connections.expire()

    # One sender for the UI-configured webhook and MCP Events subscriptions, shared with the HTTP handler.
    from .webhooks import WebhookDeliveryWorker
    webhook_delivery = WebhookDeliveryWorker(service._store)
    server = UserIOHTTPServer(
        (environment.get("USERIO_HOST", "127.0.0.1"), int(environment.get("USERIO_PORT", "18093"))),
        handler(
            service, token=token, vkid_app_id=environment.get("USERIO_VKID_APP_ID", ""),
            trusted_proxy_token=environment.get("USERIO_TRUSTED_PROXY_TOKEN", ""),
            runtime_identity=runtime_identity, webhook_delivery=webhook_delivery,
        ),
    )
    # New interactive connections are user-scoped and do not share systemd
    # Matrix/IMAP environment secrets. Legacy sidecars remain unaffected.
    from .account_connections import UserAccountPoller
    connected_poller = UserAccountPoller(service)
    connected_poller.start()
    # Voice workers are optional. Base-only installations must not import or
    # start any voice component; each worker is gated by its own pure plan.
    from .voice_runtime import voice_runtime_plan
    voice_plan = voice_runtime_plan(environment)
    inbound_calls = None
    allowed_accounts = tuple(
        item.strip() for item in
        (environment.get("USERIO_MATRIX_INBOUND_ACCOUNTS", "") or "").split(",") if item.strip())
    if voice_plan.matrix_inbound:
        from .matrix_inbound_calls import MatrixInboundCallWorker
        inbound_calls = MatrixInboundCallWorker(
            service,
            allowed_accounts=allowed_accounts,
            rtc_auth_url=environment.get("USERIO_MATRIX_RTC_AUTH_URL", ""),
        )
        inbound_calls.start()
    telegram_delivery_reconciliation = TelegramDeliveryReconciliationWorker(
        service,
        interval_seconds=float(environment.get("USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS", "5") or "5"),
    )
    telegram_delivery_reconciliation.start()
    # Owner question calls: off unless enabled; drains waiting attempts once.
    if voice_plan.question_phone_drain:
        from .question_phone_gateway import install as install_question_phone
        install_question_phone(service, environment)
    webhook_delivery.start()
    # A backend restart must not abandon a recording the worker is still making.
    if voice_plan.telemost_recorder:
        try:
            from .telemost.meetings import meetings_for
            meetings_for(service).resume()
        except Exception:
            pass
    # Matrix can recover owned spools and clear stale recorder membership,
    # but must never rejoin a room on startup.
    from .matrix_meetings import ROOT as matrix_recording_root, meetings_for as matrix_meetings_for
    if matrix_recording_root.is_dir():
        matrix_meetings_for(service).resume()
    # SIGTERM stops accepting; serve_forever returns and running requests get a
    # bounded drain. A send still running after it stays durably "sending",
    # which reconciliation resolves as unknown and never resends.
    stop = threading.Event()
    install_stop_signals(stop, lambda: threading.Thread(target=server.shutdown, daemon=True).start())
    try:
        if not stop.is_set():
            server.serve_forever(poll_interval=0.2)
    finally:
        abandoned = inflight.drain(
            float(environment.get("USERIO_SHUTDOWN_DRAIN_SECONDS", "3") or "3"))
        if abandoned:
            logging.getLogger(__name__).warning(
                "userio stop: %d request(s) still running after drain; sends stay unknown", abandoned)
        database_warmup.close()
        voice_retries.close()
        webhook_delivery.close()
        telegram_delivery_reconciliation.close()
        connected_poller.stop.set()
        if inbound_calls is not None:
            inbound_calls.stop.set()
        server.RequestHandlerClass.max_connections.close()
        with service._max_owned_lock:
            for _ref, client in service._max_owned_clients.values():
                client.close()
            service._max_owned_clients.clear()
        server.server_close()
    if stop.is_set():
        # Connector pool and daemon threads may sit in provider calls. Their
        # exit hooks would outlast the rollout grace; state is already durable.
        logging.shutdown()
        os._exit(0)


if __name__ == "__main__":
    main()
