"""Continuous Android SMS ingress owned by Universal UserIO."""
from __future__ import annotations

import argparse
import contextlib
import os
import threading
import json
import logging

log = logging.getLogger("userio.sms_ingress")

from .channels.sms_gateway import AndroidSmsGatewayClient
from .gmail_ingress import UserIOIngressClient
from .graceful_stop import Stopped, install_stop_signals


def poll_once(sink: UserIOIngressClient, gateway: AndroidSmsGatewayClient, *, user_source: str = "sms") -> int:
    delivered = 0
    accounts=getattr(sink,'accounts',lambda:[])()
    native_registered=[a for a in accounts if a.get('provider')=='sms' and a.get('transport')=='native']
    native_allowed=[a for a in native_registered if a.get('enabled') and 'read' in a.get('capabilities',[])]
    native=native_allowed[0] if len(native_allowed)==1 else None
    if native is not None and hasattr(gateway,'history'):
        cursor_key='sms-native-history:'+str(native['id'])
        raw=sink.cursor(cursor_key)
        state=json.loads(raw) if raw else {'after_id':0,'snapshot_id':0,'initialized':False}
        page=gateway.history(after_id=int(state['after_id']),snapshot_id=int(state.get('snapshot_id',0)),pending_ids=state.get('pending_ids',[]))
        for message in page['messages']:
            sink.send_message(source=user_source,account_id=str(native['id']),route_id='sms',message_id=message.message_id,sender=message.sender,body=message.body,received_at=message.received_at,direction=message.direction,reconciliation=not state['initialized'],provider_read=message.provider_read,outbox_receipt=message.outbox_receipt)
            delivered+=1
        sink.set_cursor(cursor_key,json.dumps({'after_id':int(page['next_after_id']),'snapshot_id':int(page['snapshot_id']) if page['has_more'] else 0,'initialized':bool(state['initialized'] or not page['has_more']),'pending_ids':page.get('pending_ids',[])}))
        native_messages=[]
    elif native_registered and native is None:
        # A registered but unadmitted/ambiguous native account cannot cause
        # an unscoped fallback read of the same gateway.
        native_messages=[]
    else:
        native_messages=gateway.inbound()
    for message in native_messages:
        sink.send_message(
            source=user_source,
            account_id=native['id'] if native else 'sms',
            route_id="sms",
            message_id=message.message_id,
            sender=message.sender,
            body=message.body,
            received_at=message.received_at,
        )
        delivered += 1
    # Only registered accounts of the ingress principal; no second polling worker.
    for account in accounts:
        aid=str(account.get('id') or '')
        if account.get('provider')!='sms' or not account.get('enabled') or 'read' not in account.get('capabilities',[]) or not aid.startswith('sms:') or account.get('transport')!='apk': continue
        for message in gateway.inbound(device_id=aid.removeprefix('sms:')):
            sink.send_message(source=user_source,account_id=aid,route_id='sms',message_id=message.message_id,sender=message.sender,body=message.body,received_at=message.received_at)
            delivered += 1
    return delivered


def _wait_native_read(read):
    """Wait for a read-only native HTTP companion without blocking signals.

    Python handles SIGTERM in its main thread; a foreign call can remain
    blocked after releasing the GIL. Only the provider GET runs in this
    daemon. Delivery and cursor commits stay in the interruptible main
    thread, so stopping cannot use a late result or start another read.
    """
    finished = threading.Event()
    outcome = []

    def invoke():
        try:
            outcome.append((True, read()))
        except BaseException as error:
            outcome.append((False, error))
        finally:
            finished.set()

    threading.Thread(target=invoke, daemon=True).start()
    finished.wait()
    ok, value = outcome[0]
    if ok:
        return value
    raise value


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--once", action="store_true")
    args = parser.parse_args(argv)
    gateway = AndroidSmsGatewayClient(
        os.environ["USERIO_SMS_GATEWAY_URL"], os.environ["USERIO_SMS_GATEWAY_TOKEN"],
        run_native_read=None if args.once else _wait_native_read)
    sink = UserIOIngressClient(os.environ.get("USERIO_INGRESS_URL", "http://127.0.0.1:18093"), os.environ["USERIO_API_TOKEN"])
    interval = float(os.environ.get("USERIO_SMS_POLL_INTERVAL_SECONDS", "5"))
    logging.basicConfig(level=os.environ.get("USERIO_LOG_LEVEL", "INFO"))
    stop = threading.Event()
    # A gateway history read may wait up to 65 s. A stop signal aborts it: the
    # cursor only advances after delivery and the core deduplicates messages.
    interruptible = (lambda: contextlib.nullcontext()) if args.once else install_stop_signals(stop)
    failures = 0
    while not stop.is_set():
        try:
            with interruptible():
                delivered = poll_once(sink, gateway)
            failures = 0
            if delivered:
                log.info("SMS ingress delivered %d message(s)", delivered)
            if args.once:
                break
            stop.wait(interval)
        except Stopped:
            break
        except Exception as error:
            if args.once:
                raise
            failures += 1
            delay = min(60.0, max(interval, 2 ** min(failures, 6)))
            # Provider failures must not exhaust systemd's restart allowance.
            # Keep the existing cursor; partial pages are deduplicated on retry.
            log.warning("SMS poll failed (%s); retrying in %.1fs", type(error).__name__, delay)
            stop.wait(delay)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
