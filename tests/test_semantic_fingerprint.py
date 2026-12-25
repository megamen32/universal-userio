"""Synthetic source-only regression for versioned semantic cursor/state."""
from dataclasses import replace

import pytest

from universal_userio import semantic_index as si
from universal_userio.store import SQLiteUserIOStore


def settings(collection, dims):
    return si.SemanticSettings(enabled=True, qdrant_url="https://qdrant.invalid",
        qdrant_collection=collection, embedding_url="https://embed.invalid",
        embedding_model="kalm" if dims == 3840 else "qwen3-embedding-fast-1024-v1",
        dimensions=dims)


def add(store, uid, index):
    db = store._connection
    db.execute("INSERT INTO messages(user_id,conversation_id,message_id,source,sender,body,received_at)"
               " VALUES(?,?,?,?,?,?,?)",
               (uid, "fixture-chat", f"fixture-{index}", "test", "fixture", f"synthetic {index}", index))
    db.commit()


def wire(monkeypatch):
    calls = []
    monkeypatch.setattr(si, "embed", lambda conf, texts: [[0.0] * conf.dimensions for _ in texts])
    def request(conf, method, path, body=None, **kwargs):
        calls.append((conf.qdrant_collection, method, path, body))
        return 200, {"status": "ok", "result": {"operation_id": 1, "status": "completed"}}
    monkeypatch.setattr(si, "qdrant_request", request)
    return calls


def switch(store, uid, conf):
    store.set_user_search_settings({
        "enabled": True, "qdrant_url": conf.qdrant_url, "qdrant_collection": conf.qdrant_collection,
        "embedding_url": conf.embedding_url, "embedding_model": conf.embedding_model,
        "dimensions": conf.dimensions}, user_id=uid)
    si.ensure_fingerprint(store, uid, conf)


def test_switch_and_restart_retains_old_cursor_and_new_is_independent(tmp_path, monkeypatch):
    dbfile = tmp_path / "fixture.sqlite3"
    store = SQLiteUserIOStore(dbfile)
    uid = store.owner().user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    calls = wire(monkeypatch)
    for i in range(1, 4):
        add(store, uid, i)
    switch(store, uid, old)
    si.backfill_step(store, old, user_id=uid, limit=2)
    old_cursor = si.status(store, user_id=uid)["checkpoint"]
    assert old_cursor > 0
    switch(store, uid, new)
    assert si.status(store, user_id=uid)["checkpoint"] == 0
    si.backfill_step(store, new, user_id=uid, limit=1)
    new_cursor = si.status(store, user_id=uid)["checkpoint"]
    assert new_cursor != old_cursor
    store._connection.close()
    store = SQLiteUserIOStore(dbfile)
    switch(store, uid, old)
    assert si.status(store, user_id=uid)["checkpoint"] == old_cursor
    switch(store, uid, new)
    assert si.status(store, user_id=uid)["checkpoint"] == new_cursor
    assert all((len(point["vector"]) == (3840 if collection == "legacy_kalm" else 1024))
               for collection, method, path, body in calls if method == "PUT"
               for point in (body or {}).get("points", []))


def seed_legacy(store, uid, old):
    db = store._connection
    row = db.execute("SELECT rowid,conversation_id,message_id,body FROM messages WHERE user_id=?", (uid,)).fetchone()
    rowid = row["rowid"]
    db.execute("INSERT INTO search_vector_state(message_rowid,user_id,conversation_id,message_id,body_sha256,chunks,state)"
               " VALUES(?,?,?,?,?,1,'indexed')",
               (rowid, uid, row["conversation_id"], row["message_id"], si.body_hash(row["body"])))
    si.set_meta(store, f"fingerprint:{uid}", si.config_fingerprint(old))
    si.set_meta(store, f"checkpoint:{uid}", str(rowid))
    db.commit()
    return rowid


def legacy_snapshot(store):
    return tuple(tuple(tuple(row) for row in store._connection.execute(f"SELECT * FROM {table} ORDER BY 1"))
                 for table in ("search_vector_state", "search_vector_queue", "search_vector_meta"))


def test_legacy_import_is_exact_owner_matching_once_and_transactional(tmp_path, monkeypatch):
    import sqlite3
    import pytest
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    foreign_principal, _ = store.create_user("fixture-foreign", "synthetic-password-not-real")
    foreign = foreign_principal.user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    add(store, uid, 1); add(store, foreign, 1)
    old_row = seed_legacy(store, uid, old)
    foreign_row = seed_legacy(store, foreign, old)
    before = legacy_snapshot(store)
    calls = wire(monkeypatch)
    # Unknown existing collection is not safe to use before proving distinct.
    with pytest.raises(si.SemanticUnavailable):
        si.ensure_fingerprint(store, uid, new)
    # An independently verified empty collection starts from zero, never reads
    # the legacy cursor/state, and does not require the old endpoint to work.
    si.ensure_fingerprint(store, uid, new, fresh_collection_verified=True)
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(new)) == 0
    db = store._connection
    assert db.execute("SELECT COUNT(*) FROM search_vector_state_v2").fetchone()[0] == 0
    assert legacy_snapshot(store) == before
    # Interrupt the import after namespace insertion, before copying state.
    db.execute("CREATE TRIGGER fixture_abort_import BEFORE INSERT ON search_vector_state_v2 "
               "BEGIN SELECT RAISE(ABORT,'fixture interruption'); END")
    db.commit()
    with pytest.raises(sqlite3.IntegrityError):
        si.ensure_fingerprint(store, uid, old)
    assert db.execute("SELECT COUNT(*) FROM search_vector_namespace_v2 WHERE user_id=?", (uid,)).fetchone()[0] == 1
    assert legacy_snapshot(store) == before
    db.execute("DROP TRIGGER fixture_abort_import")
    db.commit()
    si.ensure_fingerprint(store, uid, old)
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(old)) == old_row
    rows = [tuple(r) for r in db.execute("SELECT user_id,fingerprint,message_rowid FROM search_vector_state_v2")]
    assert rows == [(uid, si.config_fingerprint(old), old_row)]
    assert not any(r[2] == foreign_row for r in rows)
    assert legacy_snapshot(store) == before
    # Switching is metadata-only, and repeating import cannot copy again.
    si.ensure_fingerprint(store, uid, new)
    si.ensure_fingerprint(store, uid, old)
    assert db.execute("SELECT COUNT(*) FROM search_vector_state_v2").fetchone()[0] == 1
    assert calls == []


def test_edits_deletes_fanout_only_to_known_owner_namespaces(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    foreign_principal, _ = store.create_user("fixture-foreign", "synthetic-password-not-real")
    foreign = foreign_principal.user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    calls = wire(monkeypatch)
    for i in (1, 2):
        add(store, uid, i)
    add(store, foreign, 1)
    switch(store, uid, old); si.backfill_step(store, old, user_id=uid)
    switch(store, uid, new); si.backfill_step(store, new, user_id=uid)
    db = store._connection
    db.execute("UPDATE messages SET body='synthetic edit' WHERE user_id=? AND message_id='fixture-1'", (uid,))
    db.execute("DELETE FROM messages WHERE user_id=? AND message_id='fixture-2'", (uid,))
    db.execute("UPDATE messages SET body='foreign edit' WHERE user_id=?", (foreign,))
    db.commit()
    assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE user_id=?", (foreign,)).fetchone()[0] == 0
    for conf in (old, new):
        assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE user_id=? AND fingerprint=?",
                          (uid, si.config_fingerprint(conf))).fetchone()[0] == 2
    calls.clear()
    si.drain_queue(store, new, user_id=uid)
    assert {c[0] for c in calls} == {"new_qwen1024"}
    assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE fingerprint=?",
                      (si.config_fingerprint(old),)).fetchone()[0] == 2
    switch(store, uid, old)
    calls.clear()
    si.drain_queue(store, old, user_id=uid)
    assert {c[0] for c in calls} == {"legacy_kalm"}
    assert any("/points/delete" in c[2] for c in calls)
    assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2").fetchone()[0] == 0


def test_mismatch_and_unconfirmed_write_dont_advance_any_other_cursor(tmp_path, monkeypatch):
    import pytest
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    calls = wire(monkeypatch)
    add(store, uid, 1)
    switch(store, uid, old); si.backfill_step(store, old, user_id=uid)
    old_cursor = si.scope_checkpoint(store, uid, si.config_fingerprint(old))
    with pytest.raises(si.SemanticUnavailable, match="separate collection"):
        si.ensure_fingerprint(store, uid, replace(new, qdrant_collection=old.qdrant_collection))
    switch(store, uid, new)
    for receipt in ({}, {"status": "ok", "result": True},
                    {"status": "ok", "result": {"status": "acknowledged"}}):
        monkeypatch.setattr(si, "qdrant_request", lambda *args, **kwargs: (200, receipt))
        result = si.backfill_step(store, new, user_id=uid)
        assert result["failed"] == 1
        assert si.scope_checkpoint(store, uid, si.config_fingerprint(new)) == 0
        assert si.scope_checkpoint(store, uid, si.config_fingerprint(old)) == old_cursor
    # After restart and confirmed write, only the new cursor advances.
    store._connection.close()
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    wire(monkeypatch)
    si.backfill_step(store, new, user_id=uid)
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(new)) > 0
    assert si.scope_checkpoint(store, uid, si.config_fingerprint(old)) == old_cursor


def test_edited_while_embedding_keeps_exact_namespace_hint(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    conf = settings("new_qwen1024", 1024)
    wire(monkeypatch)
    switch(store, uid, conf)
    add(store, uid, 1)
    db = store._connection
    def embed_with_edit(settings, texts):
        db.execute("UPDATE messages SET body='new synthetic text' WHERE user_id=?", (uid,))
        db.commit()
        return [[0.0] * settings.dimensions for _ in texts]
    monkeypatch.setattr(si, "embed", embed_with_edit)
    si.drain_queue(store, conf, user_id=uid)
    assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE user_id=?", (uid,)).fetchone()[0] == 1
    wire(monkeypatch)
    si.drain_queue(store, conf, user_id=uid)
    assert db.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE user_id=?", (uid,)).fetchone()[0] == 0


def test_namespaces_are_bounded_and_same_collection_different_fingerprint_is_refused(tmp_path):
    import pytest
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    initial = settings("fixture-0", 1024)
    si.ensure_fingerprint(store, uid, initial)
    with pytest.raises(si.SemanticUnavailable, match="separate collection"):
        si.ensure_fingerprint(store, uid, replace(initial, embedding_model="another-model"))
    for i in range(1, si.MAX_FINGERPRINTS_PER_OWNER):
        si.ensure_fingerprint(store, uid, replace(initial, qdrant_collection=f"fixture-{i}"))
    with pytest.raises(si.SemanticUnavailable, match="limit"):
        si.ensure_fingerprint(store, uid, replace(initial, qdrant_collection="fixture-over-limit"))
    add(store, uid, 1)
    assert store._connection.execute("SELECT COUNT(*) FROM search_vector_queue_v2 WHERE user_id=?",
                                     (uid,)).fetchone()[0] == si.MAX_FINGERPRINTS_PER_OWNER


def test_wrong_dimension_preflight_does_not_register_new_scope_or_reset_legacy(tmp_path, monkeypatch):
    from types import SimpleNamespace
    from universal_userio.search import run_search_index
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    add(store, uid, 1)
    rowid = seed_legacy(store, uid, old)
    before = legacy_snapshot(store)
    store.set_user_search_settings({
        "enabled": True, "qdrant_url": new.qdrant_url, "qdrant_collection": new.qdrant_collection,
        "embedding_url": new.embedding_url, "embedding_model": new.embedding_model,
        "dimensions": new.dimensions}, user_id=uid)
    def wrong(*args, **kwargs):
        return 200, {"result": {"config": {"params": {"vectors": {"size": 3840}}}, "points_count": 1}}
    monkeypatch.setattr(si, "qdrant_request", wrong)
    result = run_search_index(SimpleNamespace(_store=store), user_id=uid)
    assert not result["ran"]
    assert result["checkpoint"] == 0
    assert store._connection.execute("SELECT COUNT(*) FROM search_vector_namespace_v2").fetchone()[0] == 0
    assert si.meta(store, f"checkpoint:{uid}") == str(rowid)
    assert legacy_snapshot(store) == before


def test_new_empty_collection_public_index_path_leaves_legacy_checkpoint_untouched(tmp_path, monkeypatch):
    from types import SimpleNamespace
    from universal_userio.search import run_search_index
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    old, new = settings("legacy_kalm", 3840), settings("new_qwen1024", 1024)
    add(store, uid, 1)
    legacy_row = seed_legacy(store, uid, old)
    before = legacy_snapshot(store)
    calls = []
    def request(conf, method, path, body=None, **kwargs):
        calls.append((conf.qdrant_collection, method, path))
        if method == "GET":
            return 200, {"result": {"config": {"params": {"vectors": {"size": conf.dimensions}}},
                                    "points_count": 0}}
        return 200, {"status": "ok", "result": {"operation_id": 1, "status": "completed"}}
    monkeypatch.setattr(si, "qdrant_request", request)
    monkeypatch.setattr(si, "embed", lambda conf, texts: [[0.0] * conf.dimensions for _ in texts])
    store.set_user_search_settings({
        "enabled": True, "qdrant_url": new.qdrant_url, "qdrant_collection": new.qdrant_collection,
        "embedding_url": new.embedding_url, "embedding_model": new.embedding_model,
        "dimensions": new.dimensions}, user_id=uid)
    result = run_search_index(SimpleNamespace(_store=store), user_id=uid)
    assert result["ran"] and result["indexed_messages"] == 1
    assert {c[0] for c in calls} == {"new_qwen1024"}
    assert legacy_snapshot(store) == before
    switch(store, uid, old)
    assert si.status(store, user_id=uid)["checkpoint"] == legacy_row


def test_write_confirmation_requires_completed_qdrant_receipt():
    import pytest

    for status, receipt in (
        (200, {}), (200, None), (200, {"status": "ok"}),
        (200, {"status": "ok", "result": True}),
        (200, {"status": "ok", "result": {}}),
        (200, {"status": "ok", "result": {"status": "acknowledged"}}),
        (200, {"status": "failed", "result": {"status": "completed"}}),
        (200, {"result": {"status": "completed"}}),
        (404, {"status": "ok", "result": {"status": "completed"}}),
    ):
        with pytest.raises(si.SemanticUnavailable, match="write not confirmed"):
            si.confirm_vector_write(status, receipt)
    si.confirm_vector_write(200, {"status": "ok", "result": {
        "operation_id": 42, "status": "completed"}, "time": 0.01})


def test_unknown_legacy_same_dimension_model_cannot_query_old_vectors(tmp_path, monkeypatch):
    import pytest
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    old = replace(settings("legacy_qwen", 1024), embedding_model="legacy-model")
    new = replace(old, embedding_model="new-model")
    add(store, uid, 1)
    legacy_row = seed_legacy(store, uid, old)
    before = legacy_snapshot(store)
    calls = []
    monkeypatch.setattr(si, "embed", lambda conf, texts: (
        calls.append(("embed", conf.embedding_model)) or [[1.0] * conf.dimensions]))
    monkeypatch.setattr(si, "qdrant_request", lambda *args, **kwargs: (
        calls.append(("query", args[1])) or (200, {"status": "ok", "result": []})))
    with pytest.raises(si.SemanticUnavailable, match="verify.*namespace"):
        si.search(store, new, "synthetic", user_id=uid)
    assert calls == []
    from universal_userio.search import search_coverage, search_messages
    store.set_user_search_settings({
        "enabled": True, "qdrant_url": new.qdrant_url, "qdrant_collection": new.qdrant_collection,
        "embedding_url": new.embedding_url, "embedding_model": new.embedding_model,
        "dimensions": new.dimensions}, user_id=uid)
    result = search_messages(store, "synthetic", mode="hybrid", user_id=uid)
    assert result["mode_used"] == "text"
    assert result["semantic"]["available"] is False
    assert search_coverage(store, user_id=uid)["text_only"] is True
    assert calls == []
    # The exact old fingerprint can still search during initial migration.
    assert si.search(store, old, "synthetic", user_id=uid) == []
    assert calls == [("embed", "legacy-model"), ("query", "POST")]
    assert si.meta(store, f"checkpoint:{uid}") == str(legacy_row)
    assert legacy_snapshot(store) == before


def test_malformed_qdrant_http_body_is_unconfirmed(tmp_path, monkeypatch):
    import io
    import pytest

    # No actual network; an HTTP success body that cannot be parsed must be
    # handled like a transport failure, not advance the index or crash a slice.
    conf = settings("synthetic", 1024)
    class Response(io.BytesIO):
        def getcode(self):
            return 200
    monkeypatch.setattr(si.urllib.request, "urlopen",
                        lambda *args, **kwargs: Response(b"{broken"))
    with pytest.raises(si.SemanticUnavailable, match="invalid.*response"):
        si.qdrant_request(conf, "PUT", "/collections/synthetic/points?wait=true", {})


@pytest.mark.parametrize("status", [200, 201, 202, 206])
def test_qdrant_http_actual_status_and_completed_receipt(monkeypatch, status):
    import io
    import json

    class Response(io.BytesIO):
        def getcode(self):
            return status

    conf = settings("synthetic", 1024)
    body = json.dumps({"status": "ok", "result": {"operation_id": 1, "status": "completed"}}).encode()
    monkeypatch.setattr(si.urllib.request, "urlopen", lambda *args, **kwargs: Response(body))
    if status in (200, 201):
        actual, receipt = si.qdrant_request(conf, "PUT", "/collections/synthetic/points?wait=true", {})
        assert actual == status
        si.confirm_vector_write(actual, receipt)
    else:
        with pytest.raises(si.SemanticUnavailable, match=f"qdrant http {status}"):
            si.qdrant_request(conf, "PUT", "/collections/synthetic/points?wait=true", {})


def test_qdrant_404_json_is_bounded_and_typed(tmp_path, monkeypatch):
    import io
    import pytest

    conf = settings("synthetic", 1024)
    def install(body):
        def unavailable(*args, **kwargs):
            raise si.urllib.error.HTTPError("https://fixture.invalid", 404,
                "synthetic", None, io.BytesIO(body))
        monkeypatch.setattr(si.urllib.request, "urlopen", unavailable)

    install(b'{"status":{"error":"not found"}}')
    assert si.qdrant_request(conf, "GET", "/collections/synthetic")[0] == 404
    for malformed in (b"{broken", b"[]", b"null", b""):
        install(malformed)
        with pytest.raises(si.SemanticUnavailable, match="invalid qdrant response"):
            si.qdrant_request(conf, "GET", "/collections/synthetic")
    install(b" " * 8_000_001)
    with pytest.raises(si.SemanticUnavailable, match="response exceeds limit"):
        si.qdrant_request(conf, "GET", "/collections/synthetic")


@pytest.mark.parametrize("http_status,body", [
    (404, b"{broken"),
    (404, b'{"status":{"error":"missing"}}'),
    (206, b'{"status":"ok","result":[]}'),
    (200, b'{"status":"ok","result":{"unexpected":true}}'),
    (200, b'{"status":"ok","result":[null]}'),
    (200, b'{"status":"ok","result":[{"payload":["bad"],"score":1}]}'),
    (200, b'{"status":"ok","result":[{"payload":{"message_rowid":1},"score":"bad"}]}'),
    (200, b'{"status":"ok","result":[{"payload":{"message_rowid":1},"score":NaN}]}'),
    (200, b'{"status":"ok","result":[{"payload":{"message_rowid":1},"score":Infinity}]}'),
    (200, b'{"status":{"error":"synthetic"},"result":[]}'),
    (200, b'{"result":[]}'),
])
def test_hybrid_search_keeps_text_fallback_for_bad_qdrant_http(tmp_path, monkeypatch, http_status, body):
    import io
    from universal_userio.search import search_messages

    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite3")
    uid = store.owner().user_id
    conf = settings("new_qwen1024", 1024)
    add(store, uid, 1)
    switch(store, uid, conf)
    monkeypatch.setattr(si, "embed", lambda conf, texts: [[1.0] * conf.dimensions])
    class Response(io.BytesIO):
        def getcode(self):
            return http_status
    def fake_open(*args, **kwargs):
        if http_status == 404:
            raise si.urllib.error.HTTPError("https://fixture.invalid", 404,
                "synthetic", None, io.BytesIO(body))
        return Response(body)
    monkeypatch.setattr(si.urllib.request, "urlopen", fake_open)
    result = search_messages(store, "synthetic", mode="hybrid", user_id=uid)
    assert result["mode_used"] == "text"
    assert result["semantic"]["available"] is False


@pytest.mark.parametrize("receipt", [
    {"status": "ok", "result": []},
    {"status": "ok", "result": {"config": ["bad"]}},
    {"status": "ok", "result": {"config": {"params": ["bad"]}}},
    {"status": "ok", "result": {"config": {"params": {"vectors": ["bad"]}}}},
    {"status": "ok", "result": {"config": {"params": {"vectors": {"size": "bad"}}}}},
    {"status": "ok", "result": {"config": {"params": {"vectors": {"size": 1024}}}, "points_count": "bad"}},
    {"status": {"error": "synthetic"}, "result": {"config": {"params": {"vectors": {"size": 1024}}}, "points_count": 0}},
])
def test_probe_rejects_invalid_nested_qdrant_receipt(monkeypatch, receipt):
    import io
    import json
    conf = settings("new_qwen1024", 1024)
    calls = []
    monkeypatch.setattr(si, "embed", lambda *args: calls.append("embed"))
    class Response(io.BytesIO):
        def getcode(self):
            return 200
    monkeypatch.setattr(si.urllib.request, "urlopen",
                        lambda *args, **kwargs: Response(json.dumps(receipt).encode()))
    result = si.probe(conf)
    assert result["available"] is False
    assert calls == []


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
