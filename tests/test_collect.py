from __future__ import annotations

import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from universal_userio import collect
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, *, conversation_id, latest_message):
        return "draft"


class Outbox:
    def send_reply(self, **kwargs):
        return "event_1"


def _server(tmp_path, monkeypatch) -> str:
    monkeypatch.setattr(collect, "TASKS_FILE", tmp_path / "collect-tasks.json")
    monkeypatch.setattr(collect, "RESULTS_FILE", tmp_path / "collect-results.jsonl")
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def _get(base: str, path: str, *, token: str = "test-token"):
    request = Request(base + path, headers={"Authorization": f"Bearer {token}"})
    with urlopen(request) as response:
        return response.status, json.loads(response.read())


def _post(base: str, path: str, payload: dict, *, token: str = "test-token"):
    request = Request(
        base + path, data=json.dumps(payload).encode(), method="POST",
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"},
    )
    with urlopen(request) as response:
        return response.status, json.loads(response.read())


def test_collect_tasks_results_roundtrip(tmp_path, monkeypatch) -> None:
    base = _server(tmp_path, monkeypatch)
    (tmp_path / "collect-tasks.json").write_text(json.dumps([
        {"id": "sitecart-orders", "title": "SiteCart orders", "site": "https://shop.example",
         "every_sec": 60, "active": True,
         "recipe": {"kind": "fetch", "url": "https://shop.example/api/orders"}},
        {"id": "off", "active": False, "recipe": {"kind": "fetch", "url": "https://x.example"}},
    ]), encoding="utf-8")

    status, tasks = _get(base, "/v1/collect/tasks")
    assert status == 200
    assert [t["id"] for t in tasks["tasks"]] == ["sitecart-orders"]
    assert tasks["tasks"][0]["type"] == "universal.collect.task.v1"
    assert tasks["tasks"][0]["recipe"]["url"] == "https://shop.example/api/orders"
    assert tasks["tasks"][0]["every_sec"] == 60

    try:
        _get(base, "/v1/collect/tasks", token="wrong")
    except HTTPError as error:
        assert error.code == 401
    else:
        raise AssertionError("collect tasks exposed without a valid token")

    _post(base, "/v1/collect/results", {
        "task_id": "sitecart-orders", "status": "ok", "http_status": 200,
        "data": {"orders": 3}, "agent": "test/1",
    })
    _post(base, "/v1/collect/results", {
        "task_id": "sitecart-orders", "status": "error", "http_status": 0,
        "error": "boom", "agent": "test/1",
    })
    status, results = _get(base, "/v1/collect/results?task_id=sitecart-orders")
    assert status == 200
    assert [r["status"] for r in results["results"]] == ["error", "ok"]
    assert results["results"][0]["type"] == "universal.collect.result.v1"
    assert results["results"][0]["user"]
    assert results["results"][0]["task_id"] == "sitecart-orders"

    try:
        _post(base, "/v1/collect/results", {"status": "ok", "data": None})
    except HTTPError as error:
        assert error.code == 400
    else:
        raise AssertionError("result without task_id was accepted")


def test_collect_rejects_oversized_result(tmp_path, monkeypatch) -> None:
    base = _server(tmp_path, monkeypatch)
    monkeypatch.setattr(collect, "MAX_RESULT_BYTES", 128)
    try:
        _post(base, "/v1/collect/results", {
            "task_id": "t", "status": "ok", "http_status": 200, "data": "x" * 500,
        })
    except HTTPError as error:
        assert error.code == 400
    else:
        raise AssertionError("oversized result was accepted")


def test_collect_broken_tasks_file_returns_server_error(tmp_path, monkeypatch) -> None:
    base = _server(tmp_path, monkeypatch)
    (tmp_path / "collect-tasks.json").write_text('{"not": "a list"}', encoding="utf-8")
    try:
        _get(base, "/v1/collect/tasks")
    except HTTPError as error:
        assert error.code == 500
    else:
        raise AssertionError("malformed tasks file was not reported")


def test_collect_results_ignores_valid_json_nonobjects_and_broken_lines(tmp_path, monkeypatch):
    base = _server(tmp_path, monkeypatch)
    old = {"task_id":"fixture", "status":"ok", "data":{"name":"old"}}
    new = {"task_id":"fixture", "status":"error", "error":"new"}
    (tmp_path / "collect-results.jsonl").write_text(
        "\n".join([json.dumps(old), "null", "[1,2]", "{broken", json.dumps(new), '"scalar"'])+"\n",
        encoding="utf-8",
    )
    assert _get(base, "/v1/collect/results")[1] == {"results":[new, old]}
    assert _get(base, "/v1/collect/results?task_id=fixture")[1] == {"results":[new, old]}


def check_collect_result_page(tmp_path, monkeypatch, evaluator):
    import sys
    from types import SimpleNamespace
    import pytest

    calls = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request["operation"] == "collect.select_result_page"
        assert set(request["input"]) == {"task_ids", "task_id", "limit"}
        assert len(request["input"]["task_ids"]) <= 256
        calls.append(request["input"])
        return evaluator(raw)

    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=evaluate))
    monkeypatch.setattr(collect, "RESULTS_FILE", tmp_path / "collect-results.jsonl")
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite")
    service = UserIOService(store, Generator(), Outbox())
    assert service.connector_registry.read_evaluator is evaluate
    old = {"task_id":"fixture", "status":"ok", "data":{"private":"old"}}
    new = {"task_id":"fixture", "status":"error", "error":"private-new"}
    other = {"task_id":"Fixture", "status":"ok", "data":{"private":"other"}}
    records = [old, new] + [other] * 257
    contents = "\n".join([json.dumps(records[0]), "null", json.dumps(records[1]), "{broken",
                           *(json.dumps(row) for row in records[2:]), "[1,2]"])+"\n"
    collect.RESULTS_FILE.write_text(contents, encoding="utf-8")
    server = ThreadingHTTPServer(("127.0.0.1",0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        with pytest.raises(HTTPError) as denied:
            _get(base, "/v1/collect/results?task_id=fixture", token="wrong")
        assert denied.value.code == 401 and calls == []
        assert _get(base, "/v1/collect/results?task_id=fixture&limit=2")[1] == {"results":[new,old]}
        assert len(calls) == 2
        assert calls[0]["task_ids"] == ["Fixture"] * 256
        assert calls[1]["task_ids"] == ["Fixture","fixture","fixture"]
        assert all(x["task_id"] == "fixture" and x["limit"] == 2 for x in calls)
        before = len(calls)
        assert _get(base, "/v1/collect/results?limit=0")[1] == {"results":[other]}
        assert len(calls) == before+1 and calls[-1]["limit"] == 1
        assert calls[-1]["task_ids"] == [None] * 256
        assert collect.RESULTS_FILE.read_text(encoding="utf-8") == contents
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)
        store.close()


def reference_collect_page(raw):
    request = json.loads(raw)
    inp = request["input"]
    indices = [i for i, task_id in enumerate(inp["task_ids"])
               if inp["task_id"] is None or task_id == inp["task_id"]][:inp["limit"]]
    return json.dumps({"version":1,"request_id":request["request_id"],
                       "ok":True,"result":{"indices":indices}}).encode()


def test_collect_results_public_consumer_uses_selected_core(tmp_path, monkeypatch):
    check_collect_result_page(tmp_path, monkeypatch, reference_collect_page)

def test_collect_page_caps_and_keeps_newest_objects(tmp_path, monkeypatch):
    import pytest
    path = tmp_path / "fixture.jsonl"
    monkeypatch.setattr(collect, "RESULTS_FILE", path)
    assert collect.read_results() == {"results":[]}
    rows = [{"task_id":"fixture", "n":n} for n in range(520)]
    rows.insert(517, {"task_id":7, "n":"legacy"})
    path.write_text("\n".join(json.dumps(row) for row in rows)+"\n", encoding="utf-8")
    expected = list(reversed(rows))[:500]
    assert collect.read_results(limit="999") == {"results":expected}
    assert collect.read_results(limit="999", evaluator=reference_collect_page) == {"results":expected}
    assert collect.read_results("fixture", limit="-2", evaluator=reference_collect_page) == {"results":[rows[-1]]}
    with pytest.raises(ValueError, match="limit must be an integer"):
        collect.read_results(limit="not-an-int", evaluator=reference_collect_page)


def test_collect_selected_invalid_indices_fail_closed_without_fallback(tmp_path, monkeypatch):
    import pytest
    from universal_userio.rust_core_binding import CoreBindingError
    path = tmp_path / "fixture.jsonl"
    monkeypatch.setattr(collect, "RESULTS_FILE", path)
    # Newest index0 belongs to another task; violating the filter would expose
    # an unrelated result instead of preserving the requested exact task.
    rows = [{"task_id":"fixture","data":"private-old"},
            {"task_id":"fixture","data":"private-new"},
            {"task_id":"other","data":"private-other"}]
    contents = "\n".join(json.dumps(row) for row in rows)+"\n"
    path.write_text(contents, encoding="utf-8")
    for bad in [[0], [True], [-1], [3], [1,1], [2,1], {"index":1}]:
        def evaluate(raw):
            request = json.loads(raw)
            return json.dumps({"version":1,"request_id":request["request_id"],
                               "ok":True,"result":{"indices":bad}}).encode()
        with pytest.raises(CoreBindingError):
            collect.read_results("fixture", limit="2", evaluator=evaluate)
    assert path.read_text(encoding="utf-8") == contents


def test_collect_filtered_lone_surrogate_descriptor_does_not_poison_valid_page(tmp_path, monkeypatch):
    path = tmp_path / "external-fixture.jsonl"
    monkeypatch.setattr(collect, "RESULTS_FILE", path)
    matching = {"task_id":"fixture", "status":"ok", "data":"synthetic"}
    malformed = {"task_id":"\ud800", "status":"ok", "data":"unrelated fixture"}
    unicode_row = {"task_id":"ключ😀", "status":"ok", "data":"unicode fixture"}
    # An external JSONL producer can write an escaped lone surrogate while the
    # file itself remains valid UTF-8. It cannot match a valid query.
    contents = "\n".join(json.dumps(row, ensure_ascii=True) for row in
                         [matching, malformed, unicode_row])+"\n"
    path.write_text(contents, encoding="utf-8")
    seen = []

    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request["input"])
        return reference_collect_page(raw)

    assert collect.read_results("fixture") == {"results":[matching]}
    assert collect.read_results("fixture", evaluator=evaluate) == {"results":[matching]}
    assert seen[-1]["task_ids"] == ["ключ😀", None, "fixture"]
    assert collect.read_results("ключ😀", evaluator=evaluate) == collect.read_results("ключ😀")
    # No-filter reads keep the original payload as before; only descriptor
    # crossing is restricted, never the returned record or underlying file.
    assert collect.read_results(evaluator=evaluate) == collect.read_results() == {
        "results":[unicode_row, malformed, matching]}
    assert seen[-1]["task_ids"] == [None, None, None]
    assert path.read_text(encoding="utf-8") == contents
