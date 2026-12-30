"""Prepared message batch consumer contract; synthetic data, no I/O."""
import json

import pytest

from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.source_projection import canonical_author, canonical_message_batch, canonical_source


def rows(n=256):
    channels = ("telegram", "gmail", "sms", "chatgpt", "max", "whatsapp", "matrix")
    values = []
    for i in range(n):
        channel = channels[i % len(channels)]
        shared = {"channel": channel, "account_ref": f"{channel}:{1000+i}",
                  "conversation_kind": "direct" if i % 3 else "group",
                  "peer_id": f"{2000+i}", "direction": "outgoing" if i % 2 else "incoming"}
        routing = {"author_id": i if i % 4 else 0,
                   "author_name": "  автор 🚀 " if i % 5 else "",
                   "reply_to_msg_id": i+1, "reply_to_top_id": 0,
                   "forum_topic": i % 3 == 0,
                   "is_exact_account_mention": i % 2 == 0,
                   "is_reply_to_account": 1 if i % 4 else True}
        values.append((
            {**shared, "sender": f"sender-{i}", "sender_name": "café",
             "gmail_sender_id": "synthetic@example.invalid", "routing": routing},
            {**shared, "conversation_id": f"c{i}", "message_id": f"m{i}",
             "provider_message_id": str(i+1), "routing": routing},
        ))
    return values


def native_row(request):
    payload = request["input"]
    operation = request["operation"]
    if operation == "message.project_author":
        result = canonical_author(**payload["author"], routing=payload["routing"])
    elif operation == "message.project_source":
        result = canonical_source(**payload["source"], routing=payload["routing"])
    else:
        raise AssertionError("unexpected operation")
    return {"version":1, "request_id":request["request_id"], "ok":True, "result":result}


def test_prepared_batch_matches_exact_single_call_request_and_result_order():
    prepared = rows()
    single_seen, batch_seen = [], []

    def single(raw):
        request = json.loads(raw)
        single_seen.append((request["operation"], request["input"]))
        return json.dumps(native_row(request), ensure_ascii=False).encode()

    def many(requests):
        batch_seen.append(requests)
        return [native_row(request) for request in requests]

    expected = [(canonical_author(**author, evaluator=single),
                 canonical_source(**source, evaluator=single))
                for author, source in prepared]
    actual = canonical_message_batch(many, prepared)
    assert len(batch_seen) == 1
    assert [(r["operation"], r["input"]) for r in batch_seen[0]] == single_seen
    assert actual == expected
    assert actual == [(canonical_author(**author), canonical_source(**source))
                      for author, source in prepared]
    assert len(actual) == len(prepared) == 256
    assert all(type(item[1]["invocation"]["reply"]) is bool for item in actual)


@pytest.mark.parametrize("damage", ["author_role", "source_identity", "source_invocation", "source_extra", "swapped"])
def test_failed_projection_refuses_whole_batch_without_retry(damage):
    invoked = []

    def many(requests):
        invoked.append(requests)
        results = [native_row(r) for r in requests]
        if damage == "author_role":
            results[2]["result"]["role"] = "stranger"
        elif damage == "source_identity":
            results[3]["result"]["conversation_id"] = "another"
        elif damage == "source_invocation":
            results[3]["result"]["invocation"]["reply"] = 1
        elif damage == "source_extra":
            results[3]["result"]["unexpected"] = True
        else:
            results[2], results[3] = results[3], results[2]
        return results

    with pytest.raises(CoreBindingError, match="^unknown$"):
        canonical_message_batch(many, rows(3))
    assert len(invoked) == 1
    assert len(invoked[0]) == 6


def test_bad_prepared_row_does_not_invoke_native():
    invoked = []
    prepared = rows(2)
    prepared[1][1]["unknown_arg"] = 3
    with pytest.raises(CoreBindingError, match="^unknown$"):
        canonical_message_batch(lambda r: invoked.append(r), prepared)
    assert invoked == []


def test_mixed_prepared_source_scope_is_refused_before_call():
    invoked = []
    first, second = rows(2)
    with pytest.raises(CoreBindingError, match="^unknown$"):
        canonical_message_batch(lambda r: invoked.append(r), [(first[0], second[1])])
    assert invoked == []
