"""Private parser-observed local request facts, not an admission path."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "rust/userio-native-server/src/private_request_context.rs"


def test_actual_parser_observations_and_bounds_without_new_route():
    rust = SOURCE.read_text()
    assert "request: &'a Request" in rust
    assert "request.remote_addr()" in "".join(rust.split()) or ".remote_addr()" in rust
    assert "local_host(&hosts, expected_host)" in rust
    assert "request.headers()" in rust
    assert "request.method().as_str()" in rust
    assert "request.url()" in rust
    assert "MAX_HEADER_OCCURRENCES" in rust and "MAX_PARSED_LINE_BYTES" in rust
    assert "header.field.as_str().as_str()" in rust
    assert "header.value.as_str()" in rust
    assert "println!" not in rust and "Serialize" not in rust
    assert "pub fn " not in rust
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    assert "runtime.route(request.method().as_str(), request.url())" in main
    assert "capture_local_request(" not in main
    bootstrap = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    assert "unavailable_readiness()" in bootstrap
