"""Typed message pair companion; synthetic prepared rows, no provider effects."""
import os
import sys
from types import SimpleNamespace
import pytest
from universal_userio.rust_core_binding import CoreBindingError, configured_read_evaluator
from universal_userio.source_projection import canonical_author, canonical_message_direct_batch, canonical_source
from test_message_batch_projection import rows

def reference(prepared):
    return [(canonical_author(**a), canonical_source(**s)) for a,s in prepared]

def fixture_rows():
    prepared = rows(1000)
    # Independent author vs source metadata, deliberate mismatched lexemes.
    prepared[0][0]["routing"] = {"author_name": " автор 🚀 ", "forum_topic": True}
    prepared[0][1]["routing"] = {"reply_to_msg_id": 467, "forum_topic": True}
    return prepared

def test_exact_selected_companion_and_no_fallback(monkeypatch):
    prepared = fixture_rows()[:2]
    expected = reference(prepared)
    called = []
    def evaluate(_):
        raise AssertionError("unexpected legacy ABI")
    def direct(request_id, packed):
        called.append(packed)
        assert packed[0][2] != packed[0][3]
        return {"version":1,"request_id":request_id,"ok":True,"result":[list(p) for p in expected]}
    module = SimpleNamespace(evaluate=evaluate,evaluate_message_pairs=direct)
    monkeypatch.setitem(sys.modules,"_userio_core",module)
    assert canonical_message_direct_batch(evaluate,prepared) == expected
    assert len(called) == 1
    module.evaluate_message_pairs = lambda rid, packed: {"version":1,"request_id":rid,"ok":True,"result":[[]]}
    with pytest.raises(CoreBindingError,match="^unknown$"):
        canonical_message_direct_batch(evaluate,prepared)

def test_prepared_empty_routing_reuses_only_immutable_exact_lexemes(monkeypatch):
    prepared = fixture_rows()[:3]
    for author, source in prepared[:2]:
        author["routing"] = {}
        source["routing"] = {}
    prepared[2][0]["routing"] = {"author_id": 0, "author_name": " автор 🚀 ",
                                  "forum_topic": 1, "is_reply_to_account": True}
    prepared[2][1]["routing"] = {"reply_to_msg_id": 467, "forum_topic": True}
    expected = reference(prepared)

    def evaluate(_):
        raise AssertionError("unexpected legacy ABI")

    captured = []
    def direct(request_id, packed):
        captured.append(packed)
        return {"version":1,"request_id":request_id,"ok":True,
                "result":[list(pair) for pair in expected]}

    monkeypatch.setitem(sys.modules, "_userio_core",
                        SimpleNamespace(evaluate=evaluate, evaluate_message_pairs=direct))
    assert canonical_message_direct_batch(evaluate, prepared) == expected
    assert len(captured) == 1
    packed = captured[0]
    empty = packed[0][2]
    assert type(empty) is tuple
    assert empty == ("",) * 9 + (False,) * 3
    assert all(type(value) is str for value in empty[:9])
    assert all(type(value) is bool for value in empty[9:])
    assert all(item is empty for row in packed[:2] for item in row[2:])
    with pytest.raises(TypeError):
        empty[0] = "changed"
    assert packed[2][2] == ("", " автор 🚀 ", "", "", "", "", "", "", "",
                            False, False, True)
    assert packed[2][3] == ("", "", "", "", "", "", "467", "", "",
                            True, False, False)
    assert packed[2][2] is not empty and packed[2][3] is not empty
    assert empty == ("",) * 9 + (False,) * 3


def test_mixed_scope_refuses_before_native(monkeypatch):
    prepared = fixture_rows()[:2]
    def evaluate(_): raise AssertionError("unexpected legacy ABI")
    def direct(*args): raise AssertionError("unexpected native call")
    monkeypatch.setitem(sys.modules,"_userio_core",SimpleNamespace(evaluate=evaluate,evaluate_message_pairs=direct))
    with pytest.raises(CoreBindingError,match="^unknown$"):
        canonical_message_direct_batch(evaluate,[(prepared[0][0],prepared[1][1])])

@pytest.mark.skipif(os.environ.get("USERIO_TEST_NATIVE_CORE") != "1",reason="requires installed native wheel")
def test_installed_native_pair_exact_parity_and_bad_plain_types(monkeypatch):
    import _userio_core
    monkeypatch.delenv("USERIO_CORE_READ_VALIDATION",raising=False)
    prepared = fixture_rows()
    selected = configured_read_evaluator()
    assert canonical_message_direct_batch(selected,prepared) == reference(prepared)
    a = ("telegram","telegram:1","direct","42","incoming","sender","","")
    s = ("telegram:1","c","42","direct","telegram","m","p","incoming","","")
    r = ("",)*9+(False,False,False)
    with pytest.raises(ValueError):
        _userio_core.evaluate_message_pairs("fixture",[(a,s,r,r[:-1]+(1,))])
