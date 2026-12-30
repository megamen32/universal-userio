"""Pure #199 compact JSON reference, no store, route or provider effects."""
import json
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/mcp_compaction_v1.json"


def canonical(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, allow_nan=False)


def reference():
    compact = runpy.run_path(str(ROOT / "src/universal_userio/mcp_compaction.py"))["compact_tool_result"]
    def rows(*items):
        return {"ok": True, "rows": list(items)}

    cases = [
        ("empty_false_zero_nested", "userio.fixture", rows({"id":"a", "none":None, "empty":"", "list":[], "obj":{}, "false":False, "zero":0, "nested":{"name":"fictional", "role":"", "child":{"empty":None}}, "array":[{"empty":None}]})),
        ("two_rows_no_hoist", "userio.fixture", rows({"id":"1", "source":"sms"}, {"id":"2", "source":"sms"})),
        ("four_followup_ids_and_other_id", "userio.fixture", rows(*[{"id":"same", "conversation_id":"c", "message_id":str(i), "chat_id":"chat", "reply_to_provider_message_id":"r", "text":"same", "source":"sms"} for i in range(3)])),
        ("missing_field_not_common", "userio.fixture", rows({"id":"1", "s":"x"}, {"id":"2", "s":"x"}, {"id":"3", "s":None})),
        ("strict_numeric_and_signed_zero", "userio.fixture", rows({"id":"1", "n":True, "f":1, "z":-0.0, "same_float":2.0}, {"id":"2", "n":1, "f":1.0, "z":0.0, "same_float":2.0}, {"id":"3", "n":1, "f":1.0, "z":0.0, "same_float":2.0})),
        ("nested_common_key_order", "userio.fixture", rows({"id":"1", "s":{"a":1,"b":[2.0, -0.0]}}, {"id":"2", "s":{"b":[2.0,-0.0],"a":1}}, {"id":"3", "s":{"a":1,"b":[2.0,-0.0]}})),
        ("exact_repeat_text", "userio.fixture", rows({"id":"a", "preview":"Привет 😀", "match_body":"Привет 😀"}, {"id":"b", "preview":"same", "match_body":"different"}, {"id":"c", "match_body":"text"})),
        ("python_numeric_repeat_equality", "userio.fixture", rows({"id":"a", "preview":False, "match_body":0}, {"id":"b", "preview":{"x":[1,True,-0.0]}, "match_body":{"x":[1.0,1,0]}}, {"id":"c", "preview":9007199254740992.0, "match_body":9007199254740993}, {"id":"d", "preview":18446744073709551616.0, "match_body":18446744073709551615}, {"id":"e", "preview":9007199254740992.0, "match_body":9007199254740992})),
        ("error_untouched", "userio.fixture", {"ok":False, "rows":[{"x":None}]}),
        ("schema_present_null_untouched", "userio.fixture", {"ok":True, "schema":None, "rows":[{"x":None}]}),
        ("search_fixed_untouched", "search", {"results":[{"id":"1", "title":"", "url":""}]}),
        ("fetch_fixed_untouched", "fetch", {"results":[{"id":"1", "title":"", "url":""}]}),
        ("zero_is_not_false", "userio.fixture", {"ok":0, "rows":[{"x":None,"id":"a"}]}),
        ("missing_tool", None, rows({"id":"1", "x":""})),
        ("two_lists_separate", "userio.fixture", {"a":[{"id":str(i),"source":"sms"} for i in range(3)], "b":[{"id":str(i),"source":"max"} for i in range(3)]}),
        ("common_collision_even_empty", "userio.fixture", {"a":[{"id":str(i),"s":1,"empty":None} for i in range(3)], "a_common":None}),
        ("common_name_is_another_list", "userio.fixture", {"a":[{"id":str(i),"s":1} for i in range(3)], "a_common":[{"id":str(i),"other":2} for i in range(3)]}),
        ("nested_one_dict_only", "userio.fixture", {"ok":True,"chat":{"id":"c","name":"","messages":[{"body":"a","seen_at":None}],"deeper":{"rows":[{"n":None}]}},"top_empty":""}),
        ("mixed_empty_arrays_unchanged", "userio.fixture", {"a":[], "b":[{"x":None},"mixed"], "c":[None,{}], "d":{}, "none":None}),
        ("empty_rows_preserved", "userio.fixture", rows({"x":None},{"y":""},{"z":[]})),
        ("common_fields_only_rows_preserved", "userio.fixture", rows({"x":"same"},{"x":"same"},{"x":"same"})),
        ("empty_followup_id_actual_omission", "userio.fixture", rows({"id":"", "message_id":None,"conversation_id":"c"})),
    ]
    results = []
    for name, tool, payload in cases:
        before = canonical(payload)
        expected = compact(tool, payload)
        assert canonical(payload) == before
        results.append({"name":name,"tool":tool,"payload":payload,"expected":expected})
    return results


def test_actual_mcp_compact_structural_fixture():
    assert canonical(json.loads(FIXTURE.read_text())) == canonical(reference())


def test_compaction_reference_numeric_and_list_separation():
    cases = {case["name"]:case["expected"] for case in reference()}
    common = cases["strict_numeric_and_signed_zero"]
    assert common["rows_common"] == {"same_float":2.0}
    assert isinstance(common["rows"][0]["n"], bool)
    assert canonical(common["rows"][0]["z"]) == "-0.0"
    repeats = cases["python_numeric_repeat_equality"]["rows"]
    assert "match_body" not in repeats[0] and "match_body" not in repeats[1]
    assert "match_body" in repeats[2] and "match_body" in repeats[3]
    assert "match_body" not in repeats[4]
    assert cases["two_lists_separate"]["a_common"] == {"source":"sms"}
    assert cases["two_lists_separate"]["b_common"] == {"source":"max"}
    assert cases["common_collision_even_empty"]["a_common"] is None
    assert cases["nested_one_dict_only"]["chat"]["deeper"] == {"rows":[{"n":None}]}


if __name__ == "__main__":
    FIXTURE.write_text("[\n  " + ",\n  ".join(json.dumps(case, ensure_ascii=False, allow_nan=False) for case in reference()) + "\n]\n")
