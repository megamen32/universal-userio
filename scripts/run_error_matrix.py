"""Measure correction hints on every advertised tool via the read benchmark's HTTP path."""
from __future__ import annotations

import argparse
from contextlib import ExitStack, contextmanager
import html
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import socket
import sys
from tempfile import TemporaryDirectory
from threading import Thread
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import ProxyHandler, build_opener

from run_read_bench import base_arguments, decode_mcp, mcp_request
from universal_userio.dion_calls import DionCalls
from universal_userio.matrix_calls import MatrixCalls
from universal_userio.telegram_calls import TelegramCalls
from universal_userio.telemost.meetings import Meetings
from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.http_api import handler
from universal_userio.mcp_company_search import _encode
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

# Pristine socket entry points: a nested synthetic_http must not chain through an
# outer context's guard, or its own server address looks like a foreign host.
REAL_CONNECT = socket.socket.connect
REAL_GETADDRINFO = socket.getaddrinfo

CHAT = "fixture-chat"
ACCOUNT = "telegram:fixture"
WHATSAPP_CHAT = "fixture-whatsapp-chat"
MESSAGE = "101"
ABSENT = "fixture-absent"
ALIASES = ("Telegram", "тг", "whats app")
CASE_NAMES = ("missing", "wrong_type", "unknown_extra", "nonexistent_id", *ALIASES)


class NoProvider:
    """Fail closed if a tool asks its stand-in to do provider I/O."""

    def __getattr__(self, _name):
        raise RuntimeError("stand-in provider unavailable")


def no_voice_admission(**_arguments):
    raise PermissionError("fixture voice admission not authorized")


def seed(store):
    store.register_account(account_id=ACCOUNT, provider="telegram", display_name="Fixture",
                           can_read=True, can_reply=True, credential_ref="fixture:offline")
    store.ingest(InboxMessage("telegram", MESSAGE, "fixture", "common fixture", 1700000000),
                 conversation_id=CHAT, policy=ConversationPolicy("fixture"),
                 account_ref=ACCOUNT, passive=True)
    store.register_account(account_id="whatsapp:fixture", provider="whatsapp", display_name="Fixture",
                           can_read=True, can_reply=False, credential_ref="fixture:offline")
    store.ingest(InboxMessage("whatsapp", "102", "fixture", "common fixture", 1700000000),
                 conversation_id=WHATSAPP_CHAT, policy=ConversationPolicy("fixture"),
                 account_ref="whatsapp:fixture", passive=True)


@contextmanager
def synthetic_http():
    # Allow only the in-process HTTP server; never use inherited provider config.
    with TemporaryDirectory(prefix="userio-error-matrix-") as directory, patch.dict(
        os.environ, {"HOME": directory, "USERIO_CORE_READ_VALIDATION": "python"}, clear=True
    ):
        store = SQLiteUserIOStore(Path(directory) / "matrix.sqlite3")
        try:
            seed(store)
            service = UserIOService(store, NoProvider(), NoProvider())
            # Use only synthetic receipt directories, and never admit a call
            # or recording in this HTTP matrix.
            for attribute, manager_type in (
                ("_matrix_calls", MatrixCalls), ("_telegram_calls", TelegramCalls),
                ("_dion_calls", DionCalls), ("_telemost_meetings", Meetings),
            ):
                manager = manager_type(service, root=Path(directory) / attribute)
                manager.start = no_voice_admission
                setattr(service, attribute, manager)

            class QuietHandler(handler(service, token="bench-token")):
                def log_message(self, *_args):
                    pass

            with ThreadingHTTPServer(("127.0.0.1", 0), QuietHandler) as server:
                address = server.server_address
                connect, getaddrinfo = REAL_CONNECT, REAL_GETADDRINFO

                def local_connect(sock, target):
                    if target != address:
                        raise OSError("fixture network disabled")
                    return connect(sock, target)

                def local_resolve(host, port, *args, **kwargs):
                    if (host, port) != address:
                        raise OSError("fixture DNS disabled")
                    return getaddrinfo(host, port, *args, **kwargs)

                with ExitStack() as guard:
                    guard.enter_context(patch.object(socket.socket, "connect", local_connect))
                    guard.enter_context(patch.object(socket, "getaddrinfo", local_resolve))
                    guard.enter_context(patch("subprocess.Popen", side_effect=OSError("fixture process disabled")))
                    thread = Thread(target=server.serve_forever)
                    thread.start()
                    try:
                        yield f"http://127.0.0.1:{address[1]}/mcp", store
                    finally:
                        server.shutdown()
                        thread.join()
        finally:
            store.close()


def rpc(base, method, params):
    opener = build_opener(ProxyHandler({}))
    try:
        response = opener.open(mcp_request(base, method, params), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        return decode_mcp(response.read())


def fetch_id(message):
    return _encode({"source": "telegram", "account_ref": ACCOUNT,
                    "conversation_id": CHAT, "message_id": message})


def sample(field, spec):
    if field in {"channel", "source", "provider"} and ("enum" not in spec or "telegram" in spec["enum"]):
        return "telegram"
    if spec.get("enum"):
        return spec["enum"][0]
    kind = spec.get("type")
    if kind == "string":
        if field in {"call_id", "meeting_id"}:
            return "550e8400-e29b-41d4-a716-446655440000"
        if field == "request_id":
            return "fixture-request-00000001"
        if field in {"account_ref", "account_id"}:
            return ACCOUNT
        if field in {"chat_id", "conversation_id"}:
            return CHAT
        if field == "message_id":
            return MESSAGE
        return "fixture"
    if kind in {"integer", "number"}:
        return spec.get("minimum", 1)
    if kind == "boolean":
        return False
    if kind == "array":
        return []
    return {}


def id_candidate(field, spec):
    return (re.fullmatch(r"(?:id|(?!request_|expected_|worker_)[a-z_]+_(?:id|ids)|account_ref|event_seq)", field)
            and spec.get("type") in {"string", "integer", "array"})


def cases(tool, bench):
    schema = tool["inputSchema"]
    props, required = schema.get("properties", {}), schema.get("required", [])
    args = {field: sample(field, props[field]) for field in required}
    args.update({field: value for field, value in bench.get(tool["name"], {}).items() if field in props})
    for field in ("account_ref", "conversation_id", "chat_id", "message_id"):
        if field in args:
            args[field] = sample(field, props[field])
    if tool["name"] == "fetch":
        args["id"] = fetch_id(MESSAGE)
    first = next(iter(required), None)
    if first is None:
        yield "missing", None, None
    else:
        yield "missing", first, {k: v for k, v in args.items() if k != first}
    wrong = first or next(iter(props), None)
    if wrong is None:
        yield "wrong_type", None, None
    else:
        yield "wrong_type", wrong, {**args, wrong: [] if props[wrong].get("type") == "object" else {}}
    yield "unknown_extra", "unlisted_fixture_field", {**args, "unlisted_fixture_field": True}

    id_field = next((f for f in (*required, *props) if id_candidate(f, props[f])), None)
    if id_field is None:
        yield "nonexistent_id", None, None
    else:
        kind = props[id_field].get("type")
        absent = 999999 if kind == "integer" else [ABSENT] if kind == "array" else ABSENT
        if id_field in {"call_id", "meeting_id"}:
            absent = "550e8400-e29b-41d4-a716-446655440001"
        if id_field == "account_ref":
            absent = "telegram:absent"
        if tool["name"] == "fetch":
            absent = fetch_id(ABSENT)
        yield "nonexistent_id", id_field, {**args, id_field: absent}

    channel = next((f for f in ("channel", "source", "provider") if f in props and
                    (f != "provider" or "telegram" in props[f].get("enum", ()))), None)
    for alias in ALIASES:
        if channel is None:
            yield alias, None, None
            continue
        channel_args = {**args, channel: alias}
        if tool["name"] == "userio.channels.read":
            channel_args.pop("history_limit", None)
            if alias == "whats app":
                channel_args["chat_id"] = WHATSAPP_CHAT
        yield alias, channel, channel_args


def classify(case, field, result, text):
    lowered = text.lower()
    if any(fragment in lowered for fragment in ("traceback", "internal server", "exception:", "hexadecimal uuid",
                                                "has no attribute", "unexpected keyword", "not subscriptable")):
        return "marked: internal detail"
    payload = result.get("structuredContent", {})
    if result.get("isError"):
        error = str(payload.get("error", text)).lower()
        reason = str(payload.get("code", "")).lower()
        if any(refusal in f"{reason} {error}" for refusal in (
            "read_only_token", "scope_denied", "capability_disabled", "not authorized", "full_profile_required",
            "personal_or_oauth_connection_required",
        )):
            return "marked: scope refusal"
        # The whole answer counts, as it already does for a successful one: the
        # correction may name another field than the case's, and a warning may
        # carry the allowed fields.
        answer = f"{error} {' '.join(map(str, payload.get('warnings', ()))).lower()}"
        if re.search(r"field \w+: expected", error) and (
            case not in (*ALIASES, "unknown_extra") or "allowed:" in answer
        ):
            return "recoverable"
        return "marked: no correction"
    if case == "nonexistent_id":
        empty_result = any(key in payload and not payload[key]
                           for key in ("conversation", "results", "chats", "changed", "deleted", "removed", "claimed"))
        if empty_result or not any(value for key, value in payload.items() if key not in {"ok", "warnings"}):
            return "marked: success with empty result"
        return "marked: absent ID not rejected"
    if case == "unknown_extra" and ("; known:" in lowered or "; allowed:" in lowered):
        return "recoverable"
    if case in ALIASES:
        if field == "source" and (payload.get("changed") is False or payload.get("chats") == []):
            return "marked: success with empty result"
        return "accepted"
    return "marked: invalid input accepted"


def run():
    rows = []
    with synthetic_http() as (base, store):
        tools = rpc(base, "tools/list", {})["result"]["tools"]
        bench = base_arguments(store, CHAT, CHAT)["new"]
        for tool in sorted(tools, key=lambda tool: tool["name"]):
            for case, field, args in cases(tool, bench):
                if args is None:
                    text, status = "—", "N/A: no applicable field"
                else:
                    envelope = rpc(base, "tools/call", {"name": tool["name"], "arguments": args})
                    result = envelope.get("result") or {"isError": True}
                    texts = [block["text"] for block in result.get("content", []) if block["type"] == "text"]
                    text = "\n".join(texts) or json.dumps(envelope.get("error", {}), ensure_ascii=False)
                    status = classify(case, field, result, text)
                rows.append(dict(tool=tool["name"], case=case, field=field, answer=text, status=status))
    return rows


def write_comparison(before, after, directory, baseline):
    directory.mkdir(parents=True, exist_ok=True)
    def identity(row):
        return row["tool"], row["case"], row["field"]

    def cell(row):
        answer = html.escape(row["answer"]).replace("|", "&#124;").replace("\n", "&#10;")
        return f'{row["status"]}<br><code>{answer}</code>'
    if [identity(row) for row in before] != [identity(row) for row in after]:
        raise ValueError("the baseline and candidate matrices must use the same tool cases")
    def marked(row):
        return row["status"].startswith("marked:")
    parts = []
    for offset in range(0, len(after), 350):
        path = directory / f"tool-error-matrix-{1 + offset // 350}.md"
        lines = [
            "# UserIO HTTP tool-error answers", "",
            "| Tool | Case | Field | Before status and answer | After status and answer |",
            "|---|---|---|---|---|",
        ]
        for old, new in zip(before[offset:offset + 350], after[offset:offset + 350], strict=True):
            tool, case, field = identity(new)
            lines.append(f"| `{tool}` | {case} | {field or '—'} | {cell(old)} | {cell(new)} |")
        path.write_text("\n".join(lines) + "\n")
        parts.append(f"[Part {len(parts) + 1}]({path.name})")
    lines = [
        "# UserIO HTTP tool-error matrix", "",
        f"Baseline: `{baseline}`. Candidate: this change. Python 3.12, same fixtures and cases.", "",
        f"{len({row['tool'] for row in after})} tools discovered through authenticated `tools/list`; "
        f"{len(after)} rows including non-applicable cases. Full answer texts: " + ", ".join(parts) + ".", "",
        "| Case | HTTP calls | N/A | Marked before | Marked after |",
        "|---|---:|---:|---:|---:|",
    ]
    for case in (*CASE_NAMES, "Total"):
        old = [row for row in before if case in (row["case"], "Total")]
        new = [row for row in after if case in (row["case"], "Total")]
        na = sum(row["status"].startswith("N/A") for row in new)
        lines.append(f"| {case} | {len(new) - na} | {na} | {sum(map(marked, old))} | {sum(map(marked, new))} |")
    lines += [
        "", "Marked = no usable correction, an internal detail, a scope refusal, or an absent ID not rejected.",
        "N/A = the schema has no eligible field; no artificial field was added to force a call.",
        "The benchmark uses loopback only, a disposable SQLite database, and no provider credentials.",
        "The audit reads the whole answer: an error may name another field than the case's, and a",
        "warning may carry the allowed fields.",
        "Some tools are blocked by permissions before checking the ID, and some list/filter or",
        "idempotent operations keep their empty/no-change semantics. Those answers remain marked",
        "rather than treated as evidence of actionable ID handling.",
        "", "Reproduce with the same version of `scripts/run_error_matrix.py` and `scripts/run_read_bench.py`:",
        "", "```sh",
        "PYTHONPATH=/path/to/baseline/src python scripts/run_error_matrix.py > before.json",
        f"PYTHONPATH=src python scripts/run_error_matrix.py --before before.json --baseline {baseline} --reports artifacts > after.json",
        "```",
    ]
    (directory / "tool-error-matrix.md").write_text("\n".join(lines) + "\n")
    print("\n".join(line for line in lines if line.startswith("|")), file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path)
    parser.add_argument("--baseline")
    parser.add_argument("--reports", type=Path)
    args = parser.parse_args()
    if any((args.before, args.baseline, args.reports)) and not all((args.before, args.baseline, args.reports)):
        parser.error("--before, --baseline, and --reports must be used together")
    rows = run()
    if args.before:
        write_comparison(json.loads(args.before.read_text()), rows, args.reports, args.baseline)
    print(json.dumps(rows, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
