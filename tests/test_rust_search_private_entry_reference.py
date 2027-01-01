"""Existing actual route parser + indexed exact result page, without public envelope."""
import importlib.util
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURE = HERE.parent / "rust/userio-read-store/tests/fixtures"


def sibling(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def test_native_private_exact_entry_reference():
    parser = sibling("test_rust_search_request_params_reference")
    search = sibling("test_rust_search_exact_composition_reference")
    # Actual old parse/precondition order, without running any search.
    invalid = [("scope","message"),("mode","text"),("match_type","invalid")]
    assert parser.reference(invalid,False) == {"status":403,"error":"read_capability_disabled"}
    assert parser.reference(invalid,True) == {"status":400,"error":"invalid match_type"}
    for kind in ("all","fuzzy"):
        accepted_syntax = parser.reference([("scope","message"),("mode","text"),("match_type",kind)],True)
        assert accepted_syntax["match_type"] == kind
        # The private native exact entry must refuse these valid legacy modes
        # rather than silently presenting an exact-only page (Rust test).
    store = search.fixture()
    try:
        for case in [case for filename in ("search_exact_composition.json", "search_exact_composition_filters.json")
                     for case in json.loads((FIXTURE / filename).read_text())]:
            pairs = [("scope","message"),("mode","text"),("match_type","exact"),("q",case["query"]),
                     ("limit",str(case["limit"])),("offset",str(case["offset"]))]
            for k in ("source","account_ref"):
                if case[k] is not None:
                    pairs.append((k,case[k]))
            if case["conversation_ids"] is not None:
                pairs.append(("conversation_ids",",".join(case["conversation_ids"])))
            pairs.append(("user_id","fictional-untrusted-owner"))
            params = parser.reference(pairs,True)
            assert params == dict(text=case["query"].strip(),source=case["source"],
                account_ref=case["account_ref"],limit=case["limit"],offset=case["offset"],
                match_type="exact",scope="message",mode="text",conversation_ids=case["conversation_ids"] or [])
            assert json.dumps(search.reference(store,case),sort_keys=True,ensure_ascii=False) == json.dumps(case["expected_python"],sort_keys=True,ensure_ascii=False)
            # Future actual envelope must supply coverage / workspace policy.
            # We never fabricate these fields or assert /v1/search success.
    finally:
        store._connection.close()
