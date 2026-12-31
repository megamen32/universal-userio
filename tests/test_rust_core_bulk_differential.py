"""Deterministic bulk differential checks at the selected pure-core boundary.

These are synthetic legacy-shaped rows, not provider history or an end-to-end
voice/delivery test. Both reference and compiled native evaluations use the
same wrappers and inputs. Batch timings use their actual captured pure calls,
not a hand-built approximation. Report real prepared-consumer helpers and ABI
timings separately. The unselected message helpers batch 1000 prepared pairs,
the selected contact consumer performs 1000 independent object calls, and
current search scoring has no optimized consumer path (diagnostic timing).
"""
from collections import defaultdict
import json
import os
from statistics import median
from time import perf_counter

import pytest

from universal_userio.contact_projection import project_registered_telegram_contact
from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.search import _fts_terms, _fuzzy_score
from universal_userio.source_projection import canonical_author, canonical_source


N = 1000
TIMING_REPEATS = 7
CHANNELS = ("telegram", "sms", "chatgpt", "max", "whatsapp", "matrix", "mail", "gmail")
# Empty, decomposed and composed characters, non-Latin, unusual Unicode
# whitespace, and a bounded large field. No real contacts or identifiers.
NAMES = ("", "Синтетический автор", "cafe\u0301", "café", "测试😀",
         "  fixture  ", "\u2007fixture\u00a0", "\x1cfixture\x1f", "Ж" * 8192)


def message_rows():
    for i in range(N):
        channel = CHANNELS[i % len(CHANNELS)]
        variant = i // len(CHANNELS)
        account = (f"telegram:{100000 + i}" if channel == "telegram"
                   else f"{channel}:fixture-{i}")
        group = channel == "telegram" and variant % 3 != 0
        peer = str(-200000 - i if group else 200000 + i)
        kind = "group" if group else "direct"
        direction = "outgoing" if variant % 2 else "incoming"
        sender = f"fixture-peer-{i}"
        name = NAMES[variant % len(NAMES)]
        routing = {}
        if channel == "telegram" and variant % 4:
            # Old routing metadata may contain numbers, falsey values and
            # mixed flag types, all consumed through the existing adapter.
            routing = {
                "author_id": 300000 + i if variant % 3 else 0,
                "author_name": name if variant % 3 else "",
                "author_username": f"fixture_{i}" if variant % 2 else "",
                "reply_to_msg_id": i + 1 if variant % 3 else 0,
                "reply_to_top_id": str(i + 2) if variant % 5 == 0 else "",
                "forum_topic": group,
                "is_exact_account_mention": variant % 3 == 0,
                "is_reply_to_account": 1 if variant % 3 == 1 else False,
            }
        shared = {"channel": channel, "account_ref": account,
                  "conversation_kind": kind, "peer_id": peer,
                  "direction": direction}
        yield (
            {**shared, "sender": sender, "sender_name": name,
             "gmail_sender_id": "fixture@example.invalid" if channel == "gmail" else "",
             "routing": routing},
            {**shared, "conversation_id": f"conv-fixture-{i}",
             "message_id": f"fixture-message-{i}", "provider_message_id": str(i + 1),
             "thread_id": str(i + 3) if variant % 7 == 0 else "",
             "reply_to": str(i + 4) if variant % 11 == 0 else "",
             "routing": routing},
        )


def contact_rows():
    for i in range(N):
        account = f"telegram:{100000 + i}"
        username = f"fixture_{i}"
        result = {"peer_id": str(300000 + i), "username": username,
                  "name": NAMES[(i // 10) % len(NAMES)]}
        case = i % 10
        if case == 1:
            result["username"] = username.upper()
        elif case == 2:
            result["name"] = None
        elif case == 3:
            result["account_ref"] = account
        elif case == 5:
            result["peer_id"] = "0"
        elif case == 6:
            result["username"] = "fixture_wrong"
        elif case == 7:
            result["name"] = {"not": "a string"}
        elif case == 8:
            result["account_ref"] = "telegram:fixture-other"
        elif case == 9:
            result["name"] = ""
        yield (account, username, result, case not in (5, 6, 7, 8))


def search_rows():
    terms = (("маяк", "маек"), ("café", "cafe\u0301"), ("alpha", "alpah"),
             ("世界", "世间"), ("тестовый", "тестовй"), ("ab😀c界d", "ab😀c界e"),
             ("fixture-long", "fixture-lng"), ("ab", "ac"))
    for i in range(N):
        token, alternate = terms[i % len(terms)]
        case = (i // len(terms)) % 5
        extra = f"fixture{i % 17}"
        tokens = [] if case == 0 else [token]
        if case in (3, 4):
            tokens.append(extra)
        words = [token if case == 1 else alternate, extra, "fixture", "fixture"]
        if case == 4:
            words = ["unknown", "different"]
        yield tokens, " ".join(words), words


def message_projection(row, evaluator):
    author, source = row
    return (canonical_author(**author, evaluator=evaluator),
            canonical_source(**source, evaluator=evaluator))


def contact_projection(row, evaluator):
    account, username, result, _valid = row
    return project_registered_telegram_contact(evaluator, account, username, result)


def search_projection(row, evaluator):
    tokens, body, words = row
    return (_fts_terms(tokens, evaluator=evaluator),
            _fuzzy_score(tokens, body, words, evaluator=evaluator))


def outcome(project, row, evaluator):
    try:
        return ("ok", project(row, evaluator))
    except CoreBindingError:
        # A refusal is compared as a refusal, never converted into a value or
        # retried through the Python implementation.
        return ("refused", None)


def projection_outcomes(project, rows, evaluator):
    return [outcome(project, row, evaluator) for row in rows]


def wire_json(request):
    return json.dumps(request, ensure_ascii=False, allow_nan=False).encode("utf-8")


def repeated_medians(cases):
    """Warm each whole workload, rotate order, then report medians and ranges."""
    samples = {name: [] for name, _ in cases}
    for _, run in cases:
        run()
    for iteration in range(TIMING_REPEATS):
        offset = iteration % len(cases)
        for name, run in cases[offset:] + cases[:offset]:
            start = perf_counter()
            result = run()
            elapsed_ms = (perf_counter() - start) * 1000
            samples[name].append(elapsed_ms)
            del result
    return {name: (median(values), min(values), max(values))
            for name, values in samples.items()}


def changed_fields(before, after, path="result"):
    """Identify differences without dumping the potentially large fixture rows."""
    if type(before) is not type(after):
        return [path + ".type"]
    if isinstance(before, dict) and isinstance(after, dict):
        fields = []
        for key in sorted(set(before) | set(after)):
            child = path + "." + str(key)
            if key not in before or key not in after:
                fields.append(child + ".presence")
            else:
                fields.extend(changed_fields(before[key], after[key], child))
        return fields
    if isinstance(before, (tuple, list)) and len(before) == len(after):
        fields = []
        for index, (left, right) in enumerate(zip(before, after)):
            fields.extend(changed_fields(left, right, f"{path}[{index}]"))
        return fields
    return [] if before == after else [path]


def test_bulk_reference_corpus_validity():
    messages, contacts, searches = list(message_rows()), list(contact_rows()), list(search_rows())
    assert len(messages) == len(contacts) == len(searches) == N
    assert {row[0]["channel"] for row in messages} == set(CHANNELS)
    assert {(row[0]["channel"], row[0]["direction"]) for row in messages} == {
        (channel, direction) for channel in CHANNELS for direction in ("incoming", "outgoing")
    }
    assert all(outcome(message_projection, row, None)[0] == "ok" for row in messages)
    assert all(outcome(search_projection, row, None)[0] == "ok" for row in searches)
    assert [outcome(contact_projection, row, None)[0] == "ok" for row in contacts] == [
        row[3] for row in contacts
    ]
    assert any(not row[3] for row in contacts) and any(row[3] for row in contacts)


@pytest.mark.skipif(os.environ.get("USERIO_TEST_NATIVE_CORE") != "1",
                    reason="compiled extension gate not requested")
def test_bulk_native_reference_parity_and_timings(monkeypatch, capsys):
    import _userio_core
    from universal_userio.rust_core_binding import (
        configured_read_evaluator, evaluate_batch, evaluate_result, native_batch_evaluator_for,
    )
    from universal_userio.source_projection import (
        canonical_message_batch, canonical_message_direct_batch,
    )

    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    selected = configured_read_evaluator()
    assert selected is _userio_core.evaluate
    assert native_batch_evaluator_for(selected) is _userio_core.evaluate_batch

    def old_byte_binding(raw):
        # Deliberately injected callable: the selected contact path now uses
        # its native module companion; this preserves the old bytes diagnostic.
        return _userio_core.evaluate(raw)

    def message_consumer(rows):
        return [("ok", pair) for pair in canonical_message_batch(_userio_core.evaluate_batch, rows)]

    def direct_message_consumer(rows):
        # New typed companion is diagnostic only: no production selection.
        return [("ok", pair) for pair in canonical_message_direct_batch(selected, rows)]

    def contact_consumer(rows):
        # Real selected contact projection: actual release module and normal
        # consumer dispatch, one operation per independent contact.
        return projection_outcomes(contact_projection, rows, selected)

    groups = (("message", list(message_rows()), message_projection, 2),
              ("contact", list(contact_rows()), contact_projection, 1),
              ("search", list(search_rows()), search_projection, 2))
    optimized_consumers = {"message": message_consumer, "contact": contact_consumer}
    differences = defaultdict(list)
    timing = {}
    for family, rows, project, calls_per_row in groups:
        assert len(rows) == N
        reference = projection_outcomes(project, rows, None)
        wire_requests, wire_replies = [], []

        def capture(raw):
            response = _userio_core.evaluate(raw)
            wire_requests.append(raw)
            wire_replies.append(response)
            return response

        # Capture the actual command inputs from existing validated consumers.
        # This is outside the measurement and includes rows refused by the
        # consumer (just as in the retained reference workload).
        native = projection_outcomes(project, rows, capture)
        assert len(wire_requests) == len(wire_replies) == N * calls_per_row
        requests = [json.loads(raw) for raw in wire_requests]
        replies = [json.loads(raw) for raw in wire_replies]
        assert len({request["request_id"] for request in requests}) == len(requests)
        assert all(reply.get("ok") is True for reply in replies), family
        calls = [(request["operation"], request["input"]) for request in requests]
        expected_values = [reply["result"] for reply in replies]

        # Compare ordered exact typed replies, including the native ABI
        # response correlation and all refusal-producing pure results.
        native_batch = _userio_core.evaluate_batch(requests)
        assert not changed_fields(replies, native_batch), family
        wrapper_batch = evaluate_batch(_userio_core.evaluate_batch, calls)
        assert not changed_fields(expected_values, wrapper_batch), family
        wrapper_per_row = [evaluate_result(_userio_core.evaluate, op, payload)
                           for op, payload in calls]
        assert not changed_fields(expected_values, wrapper_per_row), family

        for index, (left, right) in enumerate(zip(reference, native)):
            for field in changed_fields(left, right):
                differences[(family, field)].append(index)

        cases = (
            ("PythonConsumer", lambda: projection_outcomes(project, rows, None)),
            ("RustOldByteConsumer", lambda: projection_outcomes(project, rows, old_byte_binding)),
            ("RustRowWrapper", lambda: [evaluate_result(_userio_core.evaluate, op, payload)
                                        for op, payload in calls]),
            ("RustBatchWrapper", lambda: evaluate_batch(_userio_core.evaluate_batch, calls)),
            ("PythonJSONEncode", lambda: [wire_json(request) for request in requests]),
            ("PythonJSONDecode", lambda: [json.loads(raw) for raw in wire_replies]),
            ("RustRowABI", lambda: [_userio_core.evaluate(raw) for raw in wire_requests]),
            ("RustBatchABI", lambda: _userio_core.evaluate_batch(requests)),
        )
        optimized_consumer = optimized_consumers.get(family)
        if optimized_consumer is not None:
            optimized = optimized_consumer(rows)
            assert len(optimized) == len(reference) == N, family
            for index, (left, right) in enumerate(zip(reference, optimized)):
                for field in changed_fields(left, right):
                    differences[(family + ".optimized", field)].append(index)
            cases += (("RustOptimizedConsumer", lambda: optimized_consumer(rows)),)
        if family == "message":
            direct = direct_message_consumer(rows)
            assert len(direct) == len(reference) == N, family
            for index, (left, right) in enumerate(zip(reference, direct)):
                for field in changed_fields(left, right):
                    differences[(family + ".direct_diagnostic", field)].append(index)
            cases += (("RustUnselectedDirectMessageConsumer",
                       lambda: direct_message_consumer(rows)),)
        timing[family] = (len(calls), repeated_medians(cases))

    # RustRowABI includes native parsing/calculation/encoding; RustBatchABI
    # includes object conversion/calculation. Neither isolates Rust computation
    # alone, so subtracting phases would be misleading. Prepared-call wrapper
    # numbers are comparable to one another, not full consumer measurements.
    with capsys.disabled():
        for family, (call_count, values) in timing.items():
            python_ms = values["PythonConsumer"][0]
            rust_ms = values["RustOldByteConsumer"][0]
            print(f"bulk parity timing {family} {N} rows: "
                  f"Python={python_ms:.3f}ms RustOldByte={rust_ms:.3f}ms "
                  f"(median of {TIMING_REPEATS} warmed runs)")
            print(f"bulk native batch timing {family} {N} rows, {call_count} calls: "
                  + " ".join(f"{name}={mid:.3f}ms[{low:.3f},{high:.3f}]"
                             for name, (mid, low, high) in values.items()))
            if "RustOptimizedConsumer" in values:
                candidate = values["RustOptimizedConsumer"][0]
                route = ("selected_contact" if family == "contact"
                         else "unselected_message_helper")
                print(f"bulk prepared-consumer comparison {family} {N} rows: "
                      f"route={route} Python={python_ms:.3f}ms RustOptimized={candidate:.3f}ms "
                      f"ratio={candidate / python_ms:.3f} "
                      f"median_not_slower={candidate <= python_ms}")
            else:
                print(f"bulk prepared-consumer comparison {family}: "
                      "diagnostic only; no optimized consumer measured")
            if "RustUnselectedDirectMessageConsumer" in values:
                candidate = values["RustUnselectedDirectMessageConsumer"][0]
                print(f"bulk prepared-consumer comparison {family} {N} rows: "
                      f"route=unselected_message_direct_batch Python={python_ms:.3f}ms "
                      f"RustDirectDiagnostic={candidate:.3f}ms "
                      f"ratio={candidate / python_ms:.3f} "
                      f"median_not_slower={candidate <= python_ms}")
    # Always print the complete field/index report before asserting. This is
    # the switch-risk inventory: a non-empty entry names every observed
    # divergence, rather than hiding later rows behind the first assertion.
    # Emit the complete field/index report before the assertion. This keeps
    # every observed divergence visible in CI rather than hiding later rows
    # behind the first failed assertion.
    with capsys.disabled():
        report = {
            family: {field: indices for (group, field), indices in differences.items()
                     if group == family}
            for family in ("message", "contact", "search",
                           "message.optimized", "contact.optimized",
                           "message.direct_diagnostic")
        }
        print("bulk parity differences " + json.dumps(
            report, ensure_ascii=False, sort_keys=True))
    # Require exact parity. The coordinator's acceptance target compares the
    # real optimized consumer median against Python in EACH family, not the
    # prepared ABI timings above. First collect hosted release-wheel evidence;
    # then adopt the performance gate only for measured optimized consumers.
    assert not differences, "\n".join(
        f"{family} {field}: row indices {indices}"
        for (family, field), indices in sorted(differences.items())
    )
