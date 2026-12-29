"""Deterministic bulk differential checks at the selected pure-core boundary.

These are synthetic legacy-shaped rows, not provider history or an end-to-end
voice/delivery test. Both reference and compiled native evaluations use the
same wrapper and inputs; timing includes the native JSON round trip.
"""
from collections import defaultdict
import os
from time import perf_counter

import pytest

from universal_userio.contact_projection import project_registered_telegram_contact
from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.search import _fts_terms, _fuzzy_score
from universal_userio.source_projection import canonical_author, canonical_source


N = 1000
CHANNELS = ("telegram", "sms", "chatgpt", "max", "whatsapp", "matrix", "gmail")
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


def timed_projection(project, rows, evaluator):
    start = perf_counter()
    outcomes = [outcome(project, row, evaluator) for row in rows]
    return outcomes, (perf_counter() - start) * 1000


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

    groups = (("message", list(message_rows()), message_projection),
              ("contact", list(contact_rows()), contact_projection),
              ("search", list(search_rows()), search_projection))
    differences = defaultdict(list)
    timing = {}
    for family, rows, project in groups:
        assert len(rows) == N
        # Both selectors are explicit, not inherited from the CI environment.
        # Passing None selects the retained Python reference; the real
        # compiled callable crosses the same consumer boundary for Rust.
        monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
        outcome(project, rows[0], None)  # exclude one warm-up from timing
        reference, python_ms = timed_projection(project, rows, None)
        monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
        outcome(project, rows[0], _userio_core.evaluate)
        native, rust_ms = timed_projection(project, rows, _userio_core.evaluate)
        timing[family] = (python_ms, rust_ms)
        for index, (left, right) in enumerate(zip(reference, native)):
            for field in changed_fields(left, right):
                differences[(family, field)].append(index)
    # Visible on a successful normal pytest run, not only on failure; no
    # artificial wall-clock assertion susceptible to noisy shared CI runners.
    with capsys.disabled():
        for family, (python_ms, rust_ms) in timing.items():
            print(f"bulk parity timing {family} {N} rows: "
                  f"Python={python_ms:.3f}ms Rust={rust_ms:.3f}ms")
    assert not differences, "\n".join(
        f"{family} {field}: row indices {indices}"
        for (family, field), indices in sorted(differences.items())
    )
