"""Actual legacy pending-list GET limit and envelope on fictional observations.

The existing GET branch is executed; its pending-drafts effect is a recorder
of the selected limit, not a write. Actual SQL/post-expiry parity is covered
by the adjacent disposable legacy reference fixture.
"""
import json
from types import SimpleNamespace
from urllib.parse import parse_qs

from test_rust_pending_draft_list_reference import existing_methods, FIXTURES


def test_actual_pending_get_limit_rules_without_expiry_or_store_effect():
    cases=json.loads((FIXTURES/"pending_draft_get_limits.json").read_text())
    cases.extend([{"name":"digit-bound","raw_query":"limit="+"9"*4300,"limit":200},
                  {"name":"over-bound","raw_query":"limit="+"9"*4301,"limit":100}])
    handler=existing_methods()["admitted_get"]
    for case in cases:
        calls=[]
        replies=[]
        def pending(**kwargs):
            calls.append(kwargs)
            return [{"id":"fictional-draft","status":"proposed"}]
        store=SimpleNamespace(capability_enabled=lambda name,**kwargs: name=="read" and kwargs["user_id"]=="fixture-owner",
                              pending_drafts=pending)
        handler(SimpleNamespace(_reply=lambda status,body:replies.append((status,body))),SimpleNamespace(_store=store),
                "fixture-owner",parse_qs(case["raw_query"]))
        assert calls==[{"limit":case["limit"],"user_id":"fixture-owner"}],case["name"]
        assert replies==[(200,{"drafts":[{"id":"fictional-draft","status":"proposed"}]})]
    store=SimpleNamespace(capability_enabled=lambda *_args,**_kwargs:False,
                          pending_drafts=lambda **_kwargs:(_ for _ in ()).throw(AssertionError("read disabled")))
    replies=[]
    handler(SimpleNamespace(_reply=lambda status,body:replies.append((status,body))),SimpleNamespace(_store=store),
            "fixture-owner",{"limit":["not-an-integer"]})
    assert replies==[(403,{"error":"read_capability_disabled"})]
