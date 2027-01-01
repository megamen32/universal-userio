"""Execute only existing Python /v1/search GET parameter preconditions.

Synthetic decoded form pairs and declared already-admitted owner capability.
No authentication, search, effects or production data.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qs, urlencode

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures"
FIXTURE_NAMES = ('search_request_params.json', 'search_request_params_pagination.json', 'search_request_params_scope.json')


def old_params():
    source = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())
    fn = next(n for n in ast.walk(source) if isinstance(n, ast.FunctionDef) and n.name == "do_GET")
    branch = next(n for n in fn.body if isinstance(n, ast.If) and ast.unparse(n.test) == "path == '/v1/search'")
    assert ast.unparse(branch.body[0]) == "self._search_http(query, user_id)"
    helper = next(n for n in ast.walk(source) if isinstance(n, ast.FunctionDef) and n.name == "_search_http")
    dispatch = next(i for i, n in enumerate(helper.body)
                    if isinstance(n, ast.If) and ast.unparse(n.test) == "scope == 'message'")
    assert "capability_enabled" in ast.unparse(helper.body[1])
    call = next(n for n in ast.walk(helper.body[dispatch]) if isinstance(n, ast.Call)
                and isinstance(n.func, ast.Name) and n.func.id == "search_messages")
    message_limit = next(k.value for k in call.keywords if k.arg == "limit")
    assert ast.unparse(message_limit) == "min(limit, 200)"
    output = ast.parse("return dict(text=text, source=source, account_ref=account_ref, limit=min(limit, 200) if scope == 'message' else limit, match_type=match_type, offset=offset, conversation_ids=raw_ids, scope=scope, mode=mode)").body[0]
    fn.body = helper.body[:dispatch] + [output]
    fn.name = "params"
    fn.decorator_list = []
    return compile(ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[])), "<existing search params>", "exec")


def reference(pairs, read):
    replies = []
    request = SimpleNamespace(_reply=lambda status, body: replies.append({"status":status, **body}))
    store = SimpleNamespace(capability_enabled=lambda name, *, user_id: read if name == "read" and user_id == "fixture-owner" else False)
    ns = {"query":parse_qs(urlencode(pairs)), "user_id":"fixture-owner",
          "service":SimpleNamespace(_store=store), "principal":None}
    exec(old_params(), ns)
    got = ns["params"](request)
    return replies[0] if replies else got


def cases():
    common = [("scope", "message"), ("mode", "text")]
    seeds = [
        ("default_conversation", [], True), ("message_default_hybrid", [("scope","message")], True),
        ("default_supported", common, True), ("disabled_precedes_invalid", [("match_type","bad")], False),
        ("duplicate_blanks_and_scope", [("scope",""),("scope","message"),("scope","conversation"),("mode",""),("mode","text"),("q",""),("q","  fixture "),("q","other")], True),
        ("source_and_account", common+[("source"," TELEGRAM "),("account_ref"," account ")], True),
        ("invalid_account_first", common+[("account_ref","x"*129),("match_type","bad")], True),
        ("limit_invalid_default", common+[("limit","invalid")], True),
        ("limit_clamp_message", common+[("limit","999999999999999999999999")], True),
        ("limit_negative", common+[("limit","-999999999999999999999999")], True),
        ("limit_unicode_underscore", common+[("limit"," ١_٢ ")], True),
        ("limit_bad_underscore", common+[("limit","1__2")], True),
        ("limit_4301_digits", common+[("limit","9"*4301)], True),
        ("match_exact", common+[("match_type","exact")], True),
        ("match_fuzzy", common+[("match_type","fuzzy")], True),
        ("invalid_match", common+[("match_type"," Exact "),("offset","bad")], True),
        ("offset_unicode", common+[("offset"," +١_٢ ")], True),
        ("offset_control_separator_refused",common+[("offset","\x1c7")], True),
        ("offset_negative_huge",common+[("offset","-999999999999999999999999")], True),
        ("offset_max_i64",common+[("offset","9223372036854775807")], True),
        ("offset_positive_overflow",common+[("offset","9223372036854775808")], True),
        ("offset_bad",common+[("offset","bad"),("conversation_ids","bad space")], True),
        ("conversation_ids", common+[("conversation_ids","a,,b,a,пример_1:.-"),("conversation_ids","other")], True),
        ("empty_selection",common+[("conversation_ids",",,")], True),
        ("invalid_conversation_ids",common+[("conversation_ids","bad space")], True),
        ("too_many_ids",common+[("conversation_ids",",".join(["a"]*101))], True),
        ("long_id",common+[("conversation_ids","я"*129)], True),
        ("invalid_scope",[("scope","bad"),("mode","bad")], True),
        ("invalid_mode",[("scope","message"),("mode","bad")], True),
        ("semantic_explicit",[("scope","message"),("mode","semantic")], True),
        ("nonascii_source",common+[("source","ПРИМЕР")], True),
        ("nonascii_source_folds_ascii",common+[("source","K")], True),
        ("source_too_long",common+[("source","a"*257)], True),
        ("account_nul",common+[("account_ref","fixture\0ref")], True),
        ("q_trim_control",common+[("q","\x1c fixture \x1f")], True),
    ]
    result = []
    for name,pairs,read in seeds:
        old = reference(pairs,read)
        raw_source = parse_qs(urlencode(pairs)).get("source", [""])[0].strip()
        expected = old
        if "status" not in old and (
            old["scope"] != "message" or old["mode"] != "text"
            or old["offset"] > 2**63-1
            or (old["source"] is not None and (not raw_source.isascii() or len(old["source"])>256 or "\0" in old["source"]))
            or (old["account_ref"] is not None and "\0" in old["account_ref"])
        ):
            expected = {"status":503,"error":"search scope or mode unavailable"}
        result.append({"name":name,"pairs":pairs,"read":read,"legacy_expected":old,"native_expected":expected})
    return result


def test_native_search_request_params_reference():
    # JSON roundtrip normalizes the synthetic tuple pair representation.
    assert [case for name in FIXTURE_NAMES for case in json.loads((FIXTURE / name).read_text())] == json.loads(json.dumps(cases()))


if __name__ == "__main__":
    import sys
    if sys.argv[1:] == ["--write-fixtures"]:
        generated = cases()
        cutoffs = [0, 14, 25, None]
        for name, start, end in zip(FIXTURE_NAMES, cutoffs, cutoffs[1:]):
            (FIXTURE / name).write_text(json.dumps(generated[start:end], ensure_ascii=False, indent=2) + "\n")
    else:
        print(json.dumps(cases(), ensure_ascii=False, indent=2))
