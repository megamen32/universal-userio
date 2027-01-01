"""Pure Python standalone prepared-command benchmark (not a server endpoint)."""
from __future__ import annotations
import json
from pathlib import Path
import runpy
import sys
import time

OPS = {"message": {"message.project_author", "message.project_source"},
       "contact": {"contact.telegram_projection"},
       "search": {"search.fts_terms", "search.fuzzy_score", "search.edit_distance"}}
STRINGS = ("author_id", "author_name", "author_username", "author_first_name",
           "author_last_name", "reply_to_message_id", "reply_to_msg_id",
           "reply_to_top_id", "thread_id")
FLAGS = ("forum_topic", "is_exact_account_mention", "is_reply_to_account")
AUTHOR = ("channel", "account_ref", "conversation_kind", "peer_id", "direction",
          "sender", "sender_name", "gmail_sender_id")
SOURCE = ("account_ref", "conversation_id", "peer_id", "conversation_kind",
          "channel", "message_id", "provider_message_id", "direction", "thread_id", "reply_to")


def keys(value, names):
    return type(value) is dict and set(value) == set(names)


def plain_strings(value):
    return type(value) is list and all(type(x) is str for x in value)


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def execute(request, reference):
    rid = request.get("request_id") if type(request) is dict else None
    def invalid():
        return {"version": 1, "request_id": rid, "ok": False,
                "error": {"code": "invalid_request"}}
    if (not keys(request, ("version", "request_id", "operation", "input"))
            or type(request["version"]) is not int or request["version"] != 1
            or type(rid) is not str or not 1 <= len(rid) <= 512):
        return invalid()
    op, value = request["operation"], request["input"]
    try:
        if op in ("message.project_author", "message.project_source"):
            name, fields, func = ("author", AUTHOR, "canonical_author") if op.endswith("author") else ("source", SOURCE, "canonical_source")
            if not keys(value, (name, "routing")) or not keys(value[name], fields) or not keys(value["routing"], STRINGS + FLAGS):
                return invalid()
            routing = value["routing"]
            if any(type(x) is not str for x in value[name].values()) or any(type(routing[k]) is not str for k in STRINGS) or any(type(routing[k]) is not bool for k in FLAGS):
                return invalid()
            result = reference[func](**value[name], routing=routing, evaluator=None)
        elif op == "contact.telegram_projection":
            if not keys(value, ("account_ref", "requested_username", "result")):
                return invalid()
            result = reference["_python_reference"](**value)
        elif op == "search.fts_terms":
            if not keys(value, ("tokens",)) or not plain_strings(value["tokens"]):
                return invalid()
            exact, fuzzy = reference["_fts_terms"](value["tokens"], evaluator=None)
            result = {"exact": exact, "fuzzy": fuzzy}
        elif op == "search.fuzzy_score":
            if (not keys(value, ("tokens", "exact", "words"))
                    or not plain_strings(value["tokens"]) or not plain_strings(value["words"])
                    or type(value["exact"]) is not list or any(type(x) is not bool for x in value["exact"])
                    or len(value["tokens"]) != len(value["exact"])):
                return invalid()
            result = {"score": reference["prepared_fuzzy_score"](**value)}
        elif op == "search.edit_distance":
            if (not keys(value, ("a", "b", "maximum")) or type(value["a"]) is not str
                    or type(value["b"]) is not str or type(value["maximum"]) is not int
                    or not 0 <= value["maximum"] < 2**64):
                return invalid()
            result = {"distance": reference["_distance"](**value, evaluator=None)}
        else:
            return invalid()
    except reference["CoreBindingError"]:
        return invalid()
    return {"version": 1, "request_id": rid, "ok": True, "result": result}


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: standalone_core_python.py FIXTURE REPEAT")
    path = Path(sys.argv[1]).resolve()
    repeat = int(sys.argv[2])
    if not 1 <= repeat <= 100:
        raise ValueError("invalid repeat")
    # Only extracted, repository-owned pure Python reference definitions load.
    # No package initialization, DB, native bridge, provider adapter or network.
    reference = runpy.run_path(str(path.parent / "standalone_reference.py"))
    if "_userio_core" in sys.modules:
        raise AssertionError("native extension in Python baseline")
    with path.open("rb") as stream:
        raw = stream.read(64 * 1024 * 1024 + 1)
    if len(raw) > 64 * 1024 * 1024:
        raise ValueError("fixture too large")
    parse_ns, execute_ns, serialize_ns = [], [], []
    outputs = None
    for iteration in range(repeat):
        start = time.perf_counter_ns()
        fixture = json.loads(raw)
        if not keys(fixture, ("version", "family", "requests")) or type(fixture["version"]) is not int or fixture["version"] != 1 or fixture["family"] not in OPS or type(fixture["requests"]) is not list or not 1 <= len(fixture["requests"]) <= 4096:
            raise ValueError("invalid fixture")
        requests = fixture["requests"]
        ids = set()
        for request in requests:
            if (not keys(request, ("version", "request_id", "operation", "input"))
                    or type(request["version"]) is not int or request["version"] != 1
                    or type(request["request_id"]) is not str
                    or not 1 <= len(request["request_id"]) <= 512
                    or request["request_id"] in ids
                    or request["operation"] not in OPS[fixture["family"]]):
                raise ValueError("invalid benchmark request")
            ids.add(request["request_id"])
        parse_ns.append(time.perf_counter_ns() - start)
        del ids, request
        start = time.perf_counter_ns()
        results = [execute(x, reference) for x in requests]
        execute_ns.append(time.perf_counter_ns() - start)
        start = time.perf_counter_ns()
        encoded = encode(results)
        serialize_ns.append(time.perf_counter_ns() - start)
        del encoded
        if iteration + 1 == repeat:
            outputs = results
        else:
            del results, requests, fixture
    if "_userio_core" in sys.modules or any(name.startswith("universal_userio") for name in sys.modules):
        raise AssertionError("baseline loaded runtime package or native core")
    print(encode({"version": 1, "family": fixture["family"], "request_count": len(requests),
                  "repeat": repeat, "parse_ns": parse_ns, "execute_ns": execute_ns,
                  "serialize_ns": serialize_ns, "outputs": outputs}).decode())


if __name__ == "__main__":
    main()
