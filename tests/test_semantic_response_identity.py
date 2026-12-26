"""Synthetic response-identity pins and transport behavior for semantic indexing."""
from dataclasses import replace

import pytest

from universal_userio import semantic_index as si
from universal_userio.store import SQLiteUserIOStore
from test_semantic_fingerprint import add, settings, switch, wire


@pytest.mark.parametrize("transport", ["http", "mesh"])
@pytest.mark.parametrize("returned_model,pinned,accepted", [(None, True, False),
    ("synthetic-wrong-model", True, False), ("fixture-http", True, True),
    ("fixture-http", False, False), (123, True, False), (True, True, False),
    (["fixture-http"], True, False), ({"name": "fixture-http"}, True, False)])
def test_canonical_provenance_refuses_unverified_same_width_before_write(tmp_path, monkeypatch,
                                                                       transport, returned_model, pinned, accepted):
    import io
    import json
    from types import SimpleNamespace

    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    identity = "fixture-http" if transport == "http" else "fixture-mesh"
    if returned_model == "fixture-http":
        returned_model = identity
    conf = replace(settings("fixture-qwen1024", 1024), response_identity_version="v1",
                   expected_http_model=identity if pinned and transport == "http" else "",
                   expected_mesh_model=identity if pinned and transport == "mesh" else "")
    switch(store, uid, conf)
    add(store, uid, 1)
    response = {"data": [{"index": 0, "embedding": [1.0] * 1024}]}
    if returned_model is not None:
        response["model"] = returned_model
    body = json.dumps(response).encode()
    requests = []
    writes = []
    def mock_qdrant(conf, method, path, payload=None, **kwargs):
        writes.append((method, path))
        return 200, {"status": "ok", "result": {"status": "completed"}}
    monkeypatch.setattr(si, "qdrant_request", mock_qdrant)
    def mock_http(*args, **kwargs):
        requests.append("http")
        assert transport == "http"
        return io.BytesIO(body)
    monkeypatch.setattr(si.urllib.request, "urlopen", mock_http)
    def mock_mesh(*args, **kwargs):
        requests.append("mesh")
        assert transport == "mesh"
        return SimpleNamespace(result=body, task_id="fixture")
    monkeypatch.setattr(si, "run_task", mock_mesh)
    if transport == "mesh":
        monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", "/fixture/nonexistent.sock")
    else:
        monkeypatch.delenv("USERIO_MESH_CORE_SOCKET", raising=False)
    result = si.backfill_step(store, conf, user_id=uid)
    assert requests == ([transport] if pinned else [])
    checkpoint = si.scope_checkpoint(store, uid, si.config_fingerprint(conf))
    if accepted:
        assert result["indexed"] == 1 and len(writes) == 1 and checkpoint == 1
    else:
        assert (result["failed"], writes, checkpoint) == (1, [], 0)


def test_response_identity_pin_fingerprint_and_restart(tmp_path, monkeypatch):
    import hashlib
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    legacy = settings("legacy", 1024)
    material = "\\0".join([legacy.qdrant_url, legacy.qdrant_collection, legacy.embedding_url,
                              legacy.embedding_model, str(legacy.dimensions)])
    before = hashlib.sha256(material.encode()).hexdigest()[:32]
    assert si.config_fingerprint(legacy) == before
    assert si.config_fingerprint(replace(legacy, expected_http_model="ignored")) == before
    pinned = replace(legacy, qdrant_collection="new", response_identity_version="v1",
                     expected_http_model="fixture-http", expected_mesh_model="fixture-mesh")
    wire(monkeypatch)
    add(store, uid, 1)
    switch(store, uid, legacy)
    si.backfill_step(store, legacy, user_id=uid)
    old_checkpoint = si.scope_checkpoint(store, uid, before)
    switch(store, uid, pinned)
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(pinned)) == 0
    si.backfill_step(store, pinned, user_id=uid)
    store._connection.close()
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(pinned)) == 1
    assert si.scope_checkpoint(store, uid, before) == old_checkpoint
    with pytest.raises(si.SemanticUnavailable, match="separate collection"):
        si.ensure_fingerprint(store, uid, replace(pinned, expected_http_model="changed"))


def test_operator_response_identity_pin_default_off_and_explicit(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    assert si.resolve_settings(store, environment={}).response_identity_version == ""
    conf = si.resolve_settings(store, environment={
        "USERIO_SEARCH_RESPONSE_IDENTITY_VERSION": "v1",
        "USERIO_SEARCH_EXPECTED_HTTP_MODEL": "fixture-http",
        "USERIO_SEARCH_EXPECTED_MESH_MODEL": "fixture-mesh",
    })
    assert (conf.response_identity_version, conf.expected_http_model, conf.expected_mesh_model) == (
        "v1", "fixture-http", "fixture-mesh")



def test_response_identity_mesh_fallback_requires_independent_http_pin(monkeypatch):
    import io
    import json
    conf = replace(settings("new", 1024), response_identity_version="v1",
                   expected_mesh_model="fixture-mesh")
    monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", "/fixture/nonexistent.sock")
    monkeypatch.setattr(si, "run_task", lambda *args, **kwargs: None)
    calls = []
    monkeypatch.setattr(si.urllib.request, "urlopen", lambda *args, **kwargs: calls.append("http"))
    with pytest.raises(si.SemanticUnavailable, match="pin missing"):
        si.embed(conf, ["synthetic"])
    assert calls == []
    # Default-off legacy keeps permissive model-less response behavior.
    body = json.dumps({"data": [{"index": 0, "embedding": [1.0] * 1024}]}).encode()
    monkeypatch.setattr(si.urllib.request, "urlopen", lambda *args, **kwargs: io.BytesIO(body))
    assert len(si.embed(replace(conf, response_identity_version=""), ["synthetic"])[0]) == 1024


@pytest.mark.parametrize("version", ["v1", "unknown"])
def test_invalid_response_identity_configuration_stops_before_collection_requests(monkeypatch, version):
    conf = replace(settings("new", 1024), response_identity_version=version)
    monkeypatch.delenv("USERIO_MESH_CORE_SOCKET", raising=False)
    calls = []
    monkeypatch.setattr(si, "qdrant_request", lambda *args, **kwargs: calls.append("qdrant"))
    with pytest.raises(si.SemanticUnavailable, match="identity"):
        si.ensure_collection(conf)
    assert calls == []


def test_response_identity_mesh_fallback_uses_exact_http_pin_before_confirmed_write(tmp_path, monkeypatch):
    import io
    import json
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    conf = replace(settings("new", 1024), response_identity_version="v1",
                   expected_mesh_model="fixture-mesh", expected_http_model="fixture-http")
    switch(store, uid, conf)
    add(store, uid, 1)
    monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", "/fixture/nonexistent.sock")
    calls = []
    def mock_mesh(*args, **kwargs):
        calls.append("mesh-unavailable")
        return None
    monkeypatch.setattr(si, "run_task", mock_mesh)
    def mock_http(*args, **kwargs):
        calls.append("http")
        return io.BytesIO(json.dumps({"model": "fixture-http",
            "data": [{"index": 0, "embedding": [1.0] * 1024}]}).encode())
    monkeypatch.setattr(si.urllib.request, "urlopen", mock_http)
    def mock_qdrant(conf, method, path, body=None, **kwargs):
        assert method == "PUT" and path.endswith("/points?wait=true")
        calls.append("confirmed-write")
        return 200, {"status": "ok", "result": {"status": "completed"}}
    monkeypatch.setattr(si, "qdrant_request", mock_qdrant)
    result = si.backfill_step(store, conf, user_id=uid)
    assert calls == ["mesh-unavailable", "http", "confirmed-write"]
    assert result["indexed"] == 1 and result["failed"] == 0
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(conf)) == 1


@pytest.mark.parametrize("transport", ["http", "mesh"])
def test_response_identity_rejects_other_transport_pin_before_write(tmp_path, monkeypatch, transport):
    import io
    import json
    from types import SimpleNamespace
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    conf = replace(settings("new", 1024), response_identity_version="v1",
                   expected_http_model="fixture-http", expected_mesh_model="fixture-mesh")
    switch(store, uid, conf)
    add(store, uid, 1)
    wrong = conf.expected_mesh_model if transport == "http" else conf.expected_http_model
    body = json.dumps({"model": wrong, "data": [{"index": 0, "embedding": [1.0] * 1024}]}).encode()
    calls = []
    def mock_http(*args, **kwargs):
        calls.append("http")
        assert transport == "http"
        return io.BytesIO(body)
    def mock_mesh(*args, **kwargs):
        calls.append("mesh")
        assert transport == "mesh"
        return SimpleNamespace(result=body, task_id="fixture")
    monkeypatch.setattr(si.urllib.request, "urlopen", mock_http)
    monkeypatch.setattr(si, "run_task", mock_mesh)
    monkeypatch.setattr(si, "qdrant_request", lambda *args, **kwargs: pytest.fail("unverified vector write"))
    if transport == "mesh":
        monkeypatch.setenv("USERIO_MESH_CORE_SOCKET", "/fixture/nonexistent.sock")
    else:
        monkeypatch.delenv("USERIO_MESH_CORE_SOCKET", raising=False)
    result = si.backfill_step(store, conf, user_id=uid)
    assert calls == [transport] and result["failed"] == 1
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(conf)) == 0
