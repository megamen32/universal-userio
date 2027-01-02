"""Actual legacy HttpConnector._request on inert response/HTTPError readers only."""
import ast
import json
import urllib.error
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/telegram_registry_response_reader.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/connector_contract.py").read_text())
    cls = lambda name: next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == name)
    method = lambda cls_name, name: next(n for n in cls(cls_name).body
                                         if isinstance(n, ast.FunctionDef) and n.name == name)
    scope = dict(json=json, DEFAULT_HTTP_BYTES=2 * 1024 * 1024, _NoRedirect=lambda: object())
    exec(compile(ast.Module(body=[cls("ConnectorError"), method("HttpConnector", "_request"),
                                  method("HttpConnector", "capabilities"), method("ConnectorRegistry", "execute")],
                            type_ignores=[]), "<inert legacy request>", "exec"), scope)
    source = ast.parse((ROOT / "src/universal_userio/connector_source.py").read_text())
    fn = next(n for n in source.body if isinstance(n, ast.FunctionDef) and n.name == "resolve_source")
    end = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
               and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "event")
    row_shape = compile(ast.Module(body=fn.body[1:end], type_ignores=[]),
                        "<legacy first row checks>", "exec")
    request_id = "fictional-request"
    good_history = json.dumps({"version":1,"request_id":request_id,"ok":True,"effect":"accepted",
                               "result":{"messages":[{"peer_ref":"-1","message_ref":"2","outgoing":False,"text":"fictional"}]}})
    good_cap = '{"version":1,"capabilities":["history_page"]}'
    cases = []
    for mode, good in (("capabilities",good_cap), ("history",good_history)):
        vectors = [(200, good, None, None), (201, good, None, None), (204, "", None, None),
                   (200, "not-json", None, None), (200, "{}", None, None),
                   (200, good, None, 2_000_000), (200, good, None, 2_000_001),
                   (200, good, "read", None), (200, good, "transport", None)]
        for status in (301, 401, 403, 404, 429, 500):
            vectors.append((status, good, None, None))
        for status, raw, fault, pad_to in vectors:
            body_bytes = raw.encode()
            if pad_to is not None:
                body_bytes = body_bytes.ljust(pad_to, b" ")
            calls = []
            class Response:
                def __enter__(self): return self
                def __exit__(self, *_): return False
                def read(self, count):
                    calls.append(count)
                    if fault == "read": raise OSError("fictional")
                    return body_bytes[:count]
            def fake_open(*_args, **_kw):
                if fault == "transport": raise OSError("fictional")
                if not 200 <= status < 300:
                    raise urllib.error.HTTPError("https://fixture.invalid", status, "fictional", {}, None)
                return Response()
            scope["urllib"] = SimpleNamespace(error=urllib.error, request=SimpleNamespace(
                Request=lambda *_args, **_kw: object(), build_opener=lambda *_: SimpleNamespace(open=fake_open)))
            connector = SimpleNamespace(_token="fictional", base_url="https://fixture.invalid", timeout=5)
            connector._request = lambda path, body=None: scope["_request"](connector, path, body)
            connector.execute = lambda request: connector._request("/v1/execute", request)
            try:
                if mode == "capabilities":
                    caps = scope["capabilities"](connector)
                    expected = {"history_page":"history_page" in caps}
                else:
                    page = scope["execute"](object(), "owner", "account", "history_page",
                                           {"peer_ref":"-1","cursor":"3","limit":1},
                                           request_id=request_id, connector=connector)
                    try:
                        exec(row_shape, dict(page=page, peer_id="-1", provider_message_id="2"))
                    except ValueError as error:
                        expected = {"row_refusal":str(error)}
                    else:
                        expected = {"shape_observed":True}
            except scope["ConnectorError"] as error:
                expected = {"error":str(error),"effect":error.effect}
            assert calls == ([2_000_001] if 200 <= status < 300 and fault != "transport" else [])
            cases.append(dict(mode=mode,status=status,raw=raw,fault=fault,pad_to=pad_to,expected=expected))
    return cases


def test_exact_legacy_fixed_http_response_reader_reference():
    assert reference() == json.loads(FIXTURE.read_text())
