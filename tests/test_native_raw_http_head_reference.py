"""Exact legacy raw-header reference; fictional bytes only, no sockets."""
from pathlib import Path
import hmac
import http.client
import io
import re

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "rust/userio-read-store/src/raw_http_head.rs"


def test_legacy_configured_comparison_keeps_malformed_trailing_whitespace():
    expected = "Bearer fictional"
    for wire, legacy in [
        (b"Authorization: Bearer fictional", expected),
        (b"Authorization:   Bearer fictional", expected),
        (b"Authorization:\tBearer fictional", expected),
        (b"Authorization: Bearer fictional ", expected + " "),
        (b"Authorization: Bearer fictional\t", expected + "\t"),
        (b"Authorization: Bearer fictional  ", expected + "  "),
    ]:
        parsed = http.client.parse_headers(io.BytesIO(wire + b"\r\n\r\n"))
        raw = wire.split(b":", 1)[1].lstrip(b" \t").decode("ascii")
        assert parsed["Authorization"] == legacy == raw
        assert hmac.compare_digest(raw, expected) == (legacy == expected)
    # A parser stripping both sides would erase the distinction.
    assert "Bearer fictional ".strip() == expected


def test_source_crosschecks_maintained_parser_but_keeps_raw_value_span():
    source = RUST.read_text() + RUST.with_name("raw_http_head_wire.rs").read_text()
    assert "httparse::Request::new" in source
    assert "httparse::Status::Complete" in source
    assert r'strip_suffix("\r\n\r\n")' in source
    assert "trim_start_matches" in source and "trim_end_matches" in source
    assert "span(&raw, exact_value)" in source
    assert "parsed_header.value" in source
    assert "AmbiguousAuthorization" in source and "NotLocal" in source
    assert "UnsupportedBody" in source and "TrailingBytes" in source
    assert "checked_duration_since" in source
    assert "String::from_utf8_lossy" not in source and "unsafe" not in source
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    assert "receive_configured_raw_request(" not in main
    assert "runtime.route(request.method().as_str(), request.url())" in main
