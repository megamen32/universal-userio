from pathlib import Path
import runpy

import pytest

bench = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts" / "benchmark_search_endpoint.py"))
signature = bench["signature"]
partition = bench["partition_profile"]
pair = bench["compare_cases"]


def result(message_id="synthetic", *, age=None):
    text = {"messages": 3, "conversations": 1, "exact": True}
    if age is not None:
        text["age_seconds"] = age
    return {"ok": True, "scope": "message", "results": [{
        "message_id": message_id, "conversation_id": "chat", "source": "sms",
        "account_ref": "fixture", "match_type": "exact",
        "snippet": "fixture text", "score": 1.0, "author": {"id": "peer", "role": "interlocutor"},
        "provider_message_id": "provider-id", "deep_link": "https://fixture.invalid/app/chat/chat?m=synthetic",
    }], "coverage": {"text": text}, "mode_used": "text",
        "semantic": {"available": False, "reason": "not_requested"}, "offset": 0, "limit": 50, "next_offset": 1}


def test_signature_ignores_only_coverage_age_and_rejects_empty_or_error_results():
    assert signature(result()) == signature(result(age=2))
    assert signature(result()) != signature(result("other"))
    with pytest.raises(ValueError):
        signature({"ok": True, "scope": "message", "results": [], "coverage": {}})
    with pytest.raises(ValueError):
        signature({"ok": False})


@pytest.mark.parametrize("change", ["snippet", "score", "author", "provider_message_id", "deep_link",
                                    "next_offset", "semantic", "extra"])
def test_signature_detects_every_deterministic_response_change(change):
    original = result(age=1)
    altered = result(age=9)
    if change == "next_offset":
        del altered["next_offset"]
    elif change == "semantic":
        altered["semantic"]["reason"] = "other"
    elif change == "extra":
        altered["unexpected_field"] = True
    else:
        altered["results"][0][change] = "changed"
    assert signature(original) != signature(altered)



def test_compact_signature_resolves_only_local_common_and_requires_full_account_witness():
    full = result()
    full["results"][0]["account_ref"] = ""
    full["results"] = [{**full["results"][0], "message_id": f"fixture-{i}"}
                       for i in range(3)]
    payload = {**full, "results": [
        {key: value for key, value in row.items()
         if key not in {"source", "account_ref", "match_type"}}
        for row in full["results"]],
        "results_common": {"source": "sms", "match_type": "exact"},
        "other_common": {"account_ref": "unrelated"}}
    wire = signature(payload, compact=True)
    full_ids = signature(full)["ids"]
    assert all(identity[1] is None for identity in wire["ids"])
    bench["validate_compact_identities"](full_ids, wire["ids"])
    nonempty = [list(identity) for identity in full_ids]
    nonempty[0][1] = "expected-nonempty"
    with pytest.raises(ValueError, match="identity mismatch"):
        bench["validate_compact_identities"](nonempty, wire["ids"])
    compact_case = {"signature": wire, "cold_s": .2, "warm_median_s": .1}
    with pytest.raises(ValueError, match="missing full search identity witness"):
        pair({"exact": compact_case}, {"exact": compact_case})
    with pytest.raises(ValueError, match="search parity mismatch"):
        pair({"exact": {**compact_case, "full_ids": nonempty}}, {"exact": compact_case})
    assert pair({"exact": {**compact_case, "full_ids": full_ids}}, {"exact": compact_case})
    with pytest.raises(ValueError, match="missing hit identity"):
        signature(payload)  # full-row comparison never expands compact fields
    for change in (
        {"results_common": {"source": "sms", "match_type": "exact", "message_id": "wrong"}},
        {"results_common": {"source": "sms", "match_type": "exact", "conversation_id": "wrong"}},
        {"results_common": {"source": "sms", "match_type": "exact", "snippet": "collision"}},
        {"results_common": {"match_type": "exact"}},
        {"results_common": {"source": "sms"}},
    ):
        with pytest.raises(ValueError):
            signature({**payload, **change}, compact=True)
    missing = {**payload, "results": [dict(row) for row in payload["results"]]}
    del missing["results"][0]["message_id"]
    with pytest.raises(ValueError, match="missing hit identity"):
        signature(missing, compact=True)

def test_disjoint_profile_uses_self_not_cumulative_and_includes_fetching():
    stats = {
        ("search.py", 1, "search_coverage_payload"): (1, 1, .2, 1.8, {}),
        ("search.py", 2, "_fuzzy_score"): (1, 1, .3, 1.6, {}),
        ("~", 0, "<method 'execute' of 'sqlite3.Connection' objects>"): (1, 1, .4, .4, {}),
        ("~", 0, "<method 'fetchall' of 'sqlite3.Cursor' objects>"): (1, 1, .5, .5, {}),
        ("wrapper.py", 3, "execute"): (1, 1, .1, .9, {}),
    }
    phases = partition(stats)
    assert phases == pytest.approx({"sqlite_self_s": .9, "coverage_self_s": .2,
                                    "rank_self_s": .3, "binding_self_s": 0.0, "other_self_s": .1})


def test_comparison_rejects_parity_failure_and_mismatched_cases():
    left = {"exact": {"signature": signature(result()), "cold_s": .2, "warm_median_s": .1}}
    right = {"exact": {"signature": signature(result()), "cold_s": .4, "warm_median_s": .2}}
    assert pair(left, right)["exact"]["rust_over_python_warm"] == 2
    with pytest.raises(ValueError):
        pair(left, {"other": right["exact"]})
    right["exact"]["signature"] = signature(result("other"))
    with pytest.raises(ValueError):
        pair(left, right)


def test_synthetic_fixture_hits_all_three_real_http_cases(tmp_path, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 4)
    original = snapshot.read_bytes()
    results = bench["worker"](snapshot, 4, 2, "python")
    assert set(results) == {"exact", "typo", "attachment"}
    for result in results.values():
        assert result["signature"]["count"] == bench["MATCHES"]
        assert len(result["warm_samples_s"]) == 2
        assert result["cold_wire_bytes"] > 0
        assert len(result["warm_wire_bytes"]) == 2
        assert all(size > 0 for size in result["warm_wire_bytes"])
        assert result["signature"]["representation"] == "compact"
        assert '"results_common"' in result["signature"]["response_json"]
        assert all(identity[1] == "" for identity in result["full_ids"])
        assert all(identity[1] is None for identity in result["signature"]["ids"])
        assert result["profile"]["sqlite_self_s"] > 0
        assert result["profile"]["binding_calls"] == 0
    assert snapshot.read_bytes() == original

# This executable is only a test double; the public CLI rejects script images.
# It uses the SQLite copy passed by the harness, not a pre-computed answer.
FAKE = """
import json, os, sqlite3
from http.server import BaseHTTPRequestHandler, HTTPServer
assert os.path.dirname(os.environ["USERIO_DB_PATH"]) == os.getcwd()
assert os.environ["HOME"] == os.getcwd()
assert "USERIO_CORE_READ_VALIDATION" not in os.environ
assert "USERIO_BENCH_TEST_AMBIENT_SECRET" not in os.environ
class Handler(BaseHTTPRequestHandler):
    def reply(self, body, status=200):
        raw=json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(raw)))
        self.end_headers(); self.wfile.write(raw)
    def do_GET(self):
        if self.path == "/healthz":
            self.reply({"status":"ok","service":SERVICE})
        elif self.path == "/readyz":
            self.reply({"status":"ready" if READY else "unavailable"}, 200 if READY else 503)
        else:
            self.reply({},404)
    def do_POST(self):
        if not SEARCH:
            self.reply({},404)
            return
        assert self.path == "/mcp"
        assert self.headers["Authorization"] == "Bearer " + os.environ["USERIO_API_TOKEN"]
        call=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert call["params"]["name"] == "userio.channels.search"
        args=call["params"]["arguments"]
        prefix="attachment" if args["query"] == "кварцитовый" else "exact"
        match="fuzzy" if args["match_type"] == "fuzzy" else "exact"
        db=sqlite3.connect(os.environ["USERIO_DB_PATH"])
        rows=db.execute("SELECT source,conversation_id,message_id,sender,received_at,body,direction,provider_reply_to,provider_thread_id "
                        "FROM messages WHERE message_id LIKE ? ORDER BY received_at DESC",
                        (prefix+"-%",)).fetchall()
        count=db.execute("SELECT count(*) FROM messages").fetchone()[0]
        chats=db.execute("SELECT count(*) FROM conversations").fetchone()[0]
        db.close()
        # Model only this synthetic SMS fixture; no runtime binding, no
        # transport fallback, no production data. Every presentation field is
        # independently read or derived from the exact copied fixture rows.
        results=[{"source":source,"channel":source,"account_ref":"","peer_id":"","display_name":"",
                  "conversation_id":cid if PARITY else "wrong-"+cid,"message_id":mid,
                  "sender":sender,"received_at":received,"direction":direction,
                  "author":{"id":sender,"name":sender,"username":"","first_name":"","last_name":"","role":"interlocutor"},
                  "provider_message_id":"","thread_id":thread,"reply_to_provider_message_id":reply,
                  "snippet":body,"match_type":match,"score":0.5 if match=="fuzzy" else 1.0,
                  "deep_link":"https://msg.bezrabotnyi.com/app/chat/"+cid+"?m="+mid,
                  "provider_link":""} for source,cid,mid,sender,received,body,direction,reply,thread in rows]
        response={"ok":True,"scope":"message","mode_used":"text","results":results,
                  "coverage":{"text":{"messages":count,"conversations":chats,"exact":True}},
                  "semantic":{"available":False,"reason":"not_requested"},
                  "offset":0,"limit":args["limit"],"next_offset":len(results)}
        if CHANGE == "snippet":
            results[0]["snippet"]="wrong snippet"
        elif CHANGE == "missing_snippet":
            del results[0]["snippet"]
        elif CHANGE == "next_offset":
            del response["next_offset"]
        # Independently model only the compact wire for the synthetic SMS
        # fixture above. Do not import the runtime compaction implementation.
        compacted=[]
        for row in results:
            author={key:value for key,value in row["author"].items() if value}
            compacted.append({key:(author if key=="author" else value)
                for key,value in row.items() if value not in (None,"",[],{})})
        common={}
        for key in ("source","channel","direction","match_type","score","snippet"):
            if key in compacted[0] and all(key in row and row[key]==compacted[0][key]
                                           for row in compacted):
                common[key]=compacted[0][key]
        response["results"]=[{key:value for key,value in row.items() if key not in common}
                             for row in compacted]
        if common:
            response["results_common"]=common
        self.reply({"jsonrpc":"2.0","id":1,"result":{"isError":False,"structuredContent":response}})
server=HTTPServer(("127.0.0.1",0),Handler)
print("USERIO_NATIVE_LISTEN=127.0.0.1:"+str(server.server_port),flush=True)
server.serve_forever()
"""


def fake_standalone(tmp_path, *, ready=True, service="userio-native-server", search=True, parity=True, change=None):
    import sys
    binary = tmp_path / "fake"
    binary.write_text(f"#!{sys.executable}\nREADY={ready!r}\nSERVICE={service!r}\nSEARCH={search!r}\nPARITY={parity!r}\nCHANGE={change!r}\n" + FAKE)
    binary.chmod(0o700)
    return binary


def test_standalone_uses_identical_fixture_and_real_http_without_python_binding(tmp_path, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.setenv("USERIO_BENCH_TEST_AMBIENT_SECRET", "synthetic-only")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 3)
    original = snapshot.read_bytes()
    binary = fake_standalone(tmp_path)
    python = bench["worker"](snapshot, 3, 1, "python")
    external = bench["standalone_worker"](snapshot, 3, 1, binary)
    assert set(bench["compare_cases"](python, external)) == set(python)
    assert all(r["profile"] is None for r in external.values())
    assert snapshot.read_bytes() == original
    with pytest.raises(ValueError, match="native executable"):
        bench["validate_native_binary"](binary)


@pytest.mark.parametrize("changes, error", [
    ({"ready": False}, "readiness"),
    ({"service": "other"}, "identity"),
    ({"search": False}, "HTTP search failed"),
])
def test_standalone_refusals_never_fall_back(tmp_path, monkeypatch, changes, error):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 1)
    binary = fake_standalone(tmp_path, **changes)
    with pytest.raises((ValueError, RuntimeError), match=error):
        bench["standalone_worker"](snapshot, 1, 1, binary)


def test_standalone_results_from_wrong_identity_fail_cross_process_parity(tmp_path, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 1)
    binary = fake_standalone(tmp_path, parity=False)
    python = bench["worker"](snapshot, 1, 1, "python")
    external = bench["standalone_worker"](snapshot, 1, 1, binary)
    with pytest.raises(ValueError, match="search parity mismatch"):
        bench["compare_cases"](python, external)


@pytest.mark.parametrize("change", ["snippet", "missing_snippet", "next_offset"])
def test_standalone_presentation_or_pagination_mismatch_fails_against_python(tmp_path, monkeypatch, change):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 1)
    python = bench["worker"](snapshot, 1, 1, "python")
    external = bench["standalone_worker"](snapshot, 1, 1, fake_standalone(tmp_path, change=change))
    with pytest.raises(ValueError, match="search parity mismatch"):
        pair(python, external)


@pytest.mark.parametrize("base", ["https://127.0.0.1:1234", "http://localhost:1234",
                                  "http://192.0.2.1:1234", "http://127.0.0.1:1234/remote"])
def test_no_arbitrary_endpoint_even_if_helper_is_called_directly(base):
    with pytest.raises(ValueError, match="loopback endpoint required"):
        bench["loopback_request"](base, "/healthz")
