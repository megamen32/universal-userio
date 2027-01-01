from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1] / "scripts"))


def test_read_manifest_excludes_only_mutation_or_provider():
    from run_read_bench import partition_manifest
    manifest = [
        {"name":"userio.accounts.add","annotations":{"readOnlyHint":True}},
        {"name":"userio.meetings.telemost.get","annotations":{"readOnlyHint":True}},
        {"name":"future.local.read","annotations":{"readOnlyHint":True}},
        {"name":"write","annotations":{"readOnlyHint":False}},
    ]
    selected, excluded = partition_manifest(manifest)
    assert selected == ["future.local.read","userio.accounts.add"]
    assert excluded == {"userio.meetings.telemost.get":"provider-backed meeting read"}


def test_http_benchmark_preserves_token_and_sse_envelope(monkeypatch):
    import json
    from run_read_bench import call_http, discover_tools
    import urllib.request

    seen = []

    class Response:
        status = 200

        def __enter__(self):
            return self

        def __exit__(self, *_):
            pass

        def read(self):
            return b'data: {"jsonrpc":"2.0","result":{"tools":[],"isError":false}}\n\n'

    def open_request(request, timeout):
        seen.append((request.get_header("Authorization"), json.loads(request.data)))
        return Response()

    monkeypatch.setattr(urllib.request, "urlopen", open_request)
    url = "http://127.0.0.1:1/mcp"
    assert discover_tools(url, token="fixture-custom-token") == []
    assert call_http(url, "search", {"query": "fixture"}, token="fixture-custom-token")["ok"]
    assert seen == [
        ("Bearer fixture-custom-token", {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        ("Bearer fixture-custom-token", {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                         "params": {"name": "search", "arguments": {"query": "fixture"}}}),
    ]



def test_http_benchmark_rejects_malformed_event_stream(monkeypatch):
    from run_read_bench import call_http
    import urllib.request

    class Response:
        status = 200

        def __enter__(self):
            return self

        def __exit__(self, *_):
            pass

        def read(self):
            return b"not an SSE data: record"

    monkeypatch.setattr(urllib.request, "urlopen", lambda *_, **__: Response())
    reply = call_http("http://127.0.0.1:1/mcp", "search", {})
    assert reply["ok"] is False
    assert "invalid JSON" in reply["error"]
