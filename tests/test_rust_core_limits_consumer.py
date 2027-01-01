"""Actual semantic settings consumer; synthetic configuration only."""
import json
import os
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio.limits import Limits
from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.semantic_index import resolve_settings

DEFAULT = Limits()
FIELD = "embedding_deadline_seconds"
ENV_KEY = "USERIO_EMBEDDING_DEADLINE_SECONDS"
# More than 4300 decimal digits; hex wire is not subject to Python's decimal
# conversion limit. Existing Limits has no maximum bound.
VERY_LARGE = 1 << 16000
ROWS = [
    ("defaults", {}, {}, True, DEFAULT),
    ("environment", {ENV_KEY:"35", "MAX_MCP_FILE_BYTES":"4096"}, {}, True,
     replace(DEFAULT, embedding_deadline_seconds=35, mcp_file_bytes=4096)),
    ("saved-wins", {ENV_KEY:"35"}, {FIELD:12}, True, replace(DEFAULT, embedding_deadline_seconds=12)),
    ("saved-null-masks-env", {ENV_KEY:"35"}, {FIELD:None}, True, DEFAULT),
    ("saved-empty-masks-env", {ENV_KEY:"35"}, {FIELD:""}, True, DEFAULT),
    ("saved-invalid-masks-env", {ENV_KEY:"35"}, {FIELD:"no"}, True, DEFAULT),
    ("saved-zero-masks-env", {ENV_KEY:"35"}, {FIELD:0}, True, DEFAULT),
    ("saved-negative-masks-env", {ENV_KEY:"35"}, {FIELD:-5}, True, DEFAULT),
    ("saved-false-masks-env", {ENV_KEY:"35"}, {FIELD:False}, True, DEFAULT),
    ("saved-true", {}, {FIELD:True}, True, replace(DEFAULT, embedding_deadline_seconds=1)),
    ("saved-float", {}, {FIELD:12.9}, True, replace(DEFAULT, embedding_deadline_seconds=12)),
    ("saved-subunit-float", {}, {FIELD:0.9}, True, DEFAULT),
    ("unicode-integer", {}, {FIELD:"١٢"}, True, replace(DEFAULT, embedding_deadline_seconds=12)),
    ("integer-syntax", {}, {FIELD:" +1_234 "}, True, replace(DEFAULT, embedding_deadline_seconds=1234)),
    ("arbitrary-precision", {}, {FIELD:VERY_LARGE}, True, replace(DEFAULT, embedding_deadline_seconds=VERY_LARGE)),
    ("invalid-list", {}, {FIELD:[1]}, True, DEFAULT),
    ("invalid-object", {}, {FIELD:{"secret":"synthetic"}}, True, DEFAULT),
    ("unknown-key", {"UNKNOWN_ENV":"private"}, {"unknown":"private"}, True, DEFAULT),
    ("legacy-encoded", {}, json.dumps(json.dumps({FIELD:19})), True,
     replace(DEFAULT, embedding_deadline_seconds=19)),
    ("non-owner-no-env", {ENV_KEY:"50"}, {}, False, DEFAULT),
    ("non-owner-own-limit", {ENV_KEY:"50"}, {FIELD:15}, False, replace(DEFAULT, embedding_deadline_seconds=15)),
    ("invalid-env", {ENV_KEY:"0"}, {}, True, DEFAULT),
    ("nan-invalid", {ENV_KEY:"35"}, {FIELD:float("nan")}, True, DEFAULT),
]


class Store:
    def __init__(self, saved, own, evaluator):
        self.saved = saved
        self.own = own
        self._core_read_evaluator = evaluator

    def owner(self):
        return SimpleNamespace(user_id="owner")

    def _user(self, _):
        return "owner" if self.own else "other"

    def user_search_settings(self, **_):
        return {"limits_json":self.saved}


@pytest.fixture(params=["python", "rust"])
def evaluator(request):
    if request.param == "python":
        return None
    if os.environ.get("USERIO_TEST_NATIVE_CORE") == "1":
        import _userio_core
        return _userio_core.evaluate
    return pytest.importorskip("_userio_core").evaluate


@pytest.mark.parametrize("label,env,saved,own,expected", ROWS, ids=[row[0] for row in ROWS])
def test_actual_consumer_parity(evaluator, label, env, saved, own, expected):
    settings = resolve_settings(Store(saved, own, evaluator), environment=env)
    assert settings.limits == expected
    assert not settings.enabled  # Limits alone never enable semantic indexing.


def test_selected_consumer_transmits_only_limit_lexemes():
    seen = []
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        assert req["operation"] == "limits.resolve"
        assert req["input"] == {"saved":{FIELD:None}, "environment":{FIELD:"0x23"}}
        values = {name:hex(getattr(DEFAULT, name)) for name in DEFAULT.__dataclass_fields__}
        return json.dumps(dict(version=1, request_id=req["request_id"], ok=True,
                               result={"limits":values})).encode()
    env = {ENV_KEY:"35", "USERIO_SEARCH_QDRANT_TOKEN":"private fixture",
           "USERIO_SEARCH_EMBEDDING_TOKEN":"private fixture"}
    saved = {FIELD:None, "unknown":"private fixture"}
    assert resolve_settings(Store(saved, True, evaluate), environment=env).limits == DEFAULT
    assert len(seen) == 1


def test_selected_overflow_matches_original(evaluator):
    with pytest.raises(OverflowError):
        resolve_settings(Store({FIELD:float("inf")}, True, evaluator), environment={ENV_KEY:"35"})
    # A value in saved masks the environment before coercion can affect it.
    assert resolve_settings(Store({FIELD:12}, True, evaluator),
                            environment={ENV_KEY:float("inf")}).limits.embedding_deadline_seconds == 12


@pytest.mark.parametrize("corrupt", ["wrong-id", "extra-result", "zero", "missing", "overflow", "exception"])
def test_selected_malformed_result_never_falls_back(corrupt):
    def evaluate(raw):
        req = json.loads(raw)
        if corrupt == "exception":
            raise RuntimeError("private fixture")
        values = {name:hex(getattr(DEFAULT, name)) for name in DEFAULT.__dataclass_fields__}
        result = {"limits":values}
        response = dict(version=1,request_id=req["request_id"],ok=True,result=result)
        if corrupt == "wrong-id":
            response["request_id"] += "wrong"
        if corrupt == "extra-result":
            result["unexpected"] = True
        if corrupt == "zero":
            values[FIELD] = "0x0"
        if corrupt == "missing":
            del values[FIELD]
        if corrupt == "overflow":
            response["result"] = {"overflow":{"source":"saved","field":FIELD}}
        return json.dumps(response).encode()
    with pytest.raises(CoreBindingError,match="^unknown$"):
        resolve_settings(Store({}, True, evaluate), environment={})


def test_unselected_overflow_marker_is_not_authoritative():
    def evaluate(raw):
        req = json.loads(raw)
        return json.dumps(dict(version=1,request_id=req["request_id"],ok=True,
            result={"overflow":{"source":"environment","field":FIELD}})).encode()
    with pytest.raises(CoreBindingError,match="^unknown$"):
        resolve_settings(Store({FIELD:12},True,evaluate),environment={ENV_KEY:float("inf")})


def _legacy_chunk_text(body, size):
    text = " ".join(str(body or "").split())
    chunks = []
    while len(text) > size:
        cut = text.rfind(" ", 0, size)
        if cut < size // 2:
            cut = size
        chunks.append(text[:cut].strip())
        text = text[cut:].strip()
    if text:
        chunks.append(text)
    return chunks


def _chunk_reference_evaluator(seen):
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        assert req["operation"] == "semantic.chunk_text"
        data = req["input"]
        assert set(data) == {"text", "size"}
        assert data["text"] == " ".join(data["text"].split())
        return json.dumps(dict(version=1, request_id=req["request_id"], ok=True,
            result={"chunks":_legacy_chunk_text(data["text"], data["size"])}),
            ensure_ascii=False).encode()
    return evaluate


def _check_actual_chunk_consumer(tmp_path, monkeypatch, evaluator):
    import sys
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio import semantic_index as semantic

    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    store = SQLiteUserIOStore(tmp_path / "synthetic-chunks.sqlite")
    service = UserIOService(store, object(), object())
    uid = store.default_user_id
    body = "  абв\u001c界\t " * 2500 + "Z" * 3500 + " \u00a0 конец  "
    service.receive(InboxMessage("sms","fixture-message","fixture-sender",body,1.0),route_id="sms")
    rows = store._connection.execute(
        "SELECT rowid,user_id,conversation_id,message_id,body FROM messages WHERE user_id=?", (uid,)).fetchall()
    assert len(rows) == 1
    body = rows[0]["body"]
    expected = _legacy_chunk_text(body, semantic.CHUNK_CHARS)
    assert len(expected) > semantic.CHUNKS_PER_REQUEST
    settings = semantic.SemanticSettings(enabled=True,qdrant_url="https://fixture.invalid",
        qdrant_collection="synthetic",embedding_url="https://fixture.invalid",
        embedding_model="fixture",dimensions=2)
    embedded, writes = [], []
    # These stubs are mandatory and only record the already-planned values.
    # No model, socket, HTTP, or real recipient is contacted.
    def fake_embed(_settings, texts):
        embedded.extend(texts)
        assert len(texts) <= semantic.CHUNKS_PER_REQUEST
        return [[0.25, 0.5] for _ in texts]
    def fake_qdrant(_settings, method, path, payload, **_):
        assert method == "PUT" and path == "/collections/synthetic/points?wait=true"
        writes.extend(payload["points"])
        return 200, {"status":"ok","result":{"status":"completed"}}
    monkeypatch.setattr(semantic,"embed",fake_embed)
    monkeypatch.setattr(semantic,"qdrant_request",fake_qdrant)
    before = semantic.index_rows(store,settings,rows,uid=uid)
    baseline = list(writes)
    assert embedded == expected
    assert before["indexed"] == 1 and before["chunks"] == len(expected)
    for index, point in enumerate(baseline):
        assert point["id"] == semantic.point_id(uid, int(rows[0]["rowid"]), index)
        assert point["payload"]["chunk"] == index
        assert point["payload"]["body_sha256"] == semantic.body_hash(body)
        assert point["payload"]["message_id"] == rows[0]["message_id"]
    embedded.clear(); writes.clear()
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=evaluator))
    selected = UserIOService(store, object(), object())
    assert selected.connector_registry.read_evaluator is evaluator
    after = semantic.index_rows(store,settings,rows,uid=uid)
    assert after == before
    assert embedded == expected and writes == baseline
    store.close()


def test_actual_index_rows_uses_selected_chunk_partition(tmp_path, monkeypatch):
    seen = []
    _check_actual_chunk_consumer(tmp_path, monkeypatch, _chunk_reference_evaluator(seen))
    assert len(seen) == 1 and seen[0]["operation"] == "semantic.chunk_text"


CHUNK_ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/semantic_chunk_v1.json").read_text())


@pytest.mark.parametrize("row", CHUNK_ROWS, ids=[row["id"] for row in CHUNK_ROWS])
def test_chunk_partition_frozen_reference_and_selected(row, evaluator):
    from universal_userio.semantic_index import chunk_text
    assert _legacy_chunk_text(row["body"], row["size"]) == row["chunks"]
    assert chunk_text(row["body"], row["size"], evaluator=evaluator) == row["chunks"]


def test_chunk_mock_reference_preserves_python_normalization():
    from universal_userio.semantic_index import chunk_text
    seen = []
    evaluate = _chunk_reference_evaluator(seen)
    for row in CHUNK_ROWS:
        assert chunk_text(row["body"], row["size"], evaluator=evaluate) == row["chunks"]
    assert [req["input"]["text"] for req in seen] == [row["text"] for row in CHUNK_ROWS]


@pytest.mark.parametrize("chunks", [
    [], ["abc"], ["ab","cde"], ["abcde"], ["abc","xy"], ["abc","de","extra"], [True],
])
def test_bad_chunk_result_rejected_before_effects(chunks):
    from universal_userio.semantic_index import chunk_text
    def invalid(raw):
        req = json.loads(raw)
        return json.dumps(dict(version=1, request_id=req["request_id"], ok=True,
            result={"chunks":chunks})).encode()
    with pytest.raises(CoreBindingError,match="^unknown$"):
        chunk_text("abcde",3,evaluator=invalid)


@pytest.mark.skipif(os.environ.get("USERIO_TEST_NATIVE_CORE") != "1", reason="compiled extension gate")
def test_actual_index_rows_compiled_chunk_partition(tmp_path, monkeypatch):
    import _userio_core
    _check_actual_chunk_consumer(tmp_path, monkeypatch, _userio_core.evaluate)


def test_invalid_selected_chunk_stops_actual_index_before_any_effect(tmp_path, monkeypatch):
    import sys
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio import semantic_index as semantic
    def invalid(raw):
        req = json.loads(raw)
        assert req["operation"] == "semantic.chunk_text"
        return json.dumps(dict(version=1,request_id=req["request_id"],ok=True,
            result={"chunks":["ab","cde"]})).encode()
    def forbidden(*_args,**_kwargs):
        raise AssertionError("invalid chunk result escaped the pure pre-effect boundary")
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    monkeypatch.setenv("USERIO_CONNECTORS_V1","[]")
    store = SQLiteUserIOStore(tmp_path/"invalid-chunk.sqlite")
    service = UserIOService(store,object(),object())
    service.receive(InboxMessage("sms","invalid-fixture","fixture","abcde",1.0),route_id="sms")
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",SimpleNamespace(evaluate=invalid))
    selected = UserIOService(store,object(),object())
    assert selected.connector_registry.read_evaluator is invalid
    uid = store.default_user_id
    rows = store._connection.execute(
        "SELECT rowid,user_id,conversation_id,message_id,body FROM messages WHERE user_id=?", (uid,)).fetchall()
    monkeypatch.setattr(semantic,"embed",forbidden)
    monkeypatch.setattr(semantic,"qdrant_request",forbidden)
    before = store._connection.execute("SELECT COUNT(*) FROM search_vector_state_v2").fetchone()[0]
    with pytest.raises(CoreBindingError,match="^unknown$"):
        semantic.index_rows(store,semantic.SemanticSettings(enabled=True),rows,uid=uid)
    assert store._connection.execute("SELECT COUNT(*) FROM search_vector_state_v2").fetchone()[0] == before
    store.close()
