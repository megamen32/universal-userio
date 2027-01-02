"""Source linkage guard only; Rust fixture separately exercises the opaque runtime."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1] / "rust/userio-read-store/src"


def test_existing_verified_reading_route_has_exact_concrete_store_dependency():
    concrete = (ROOT / "concrete_owner_read_service.rs").read_text()
    guard = re.search(
        r'if method != "GET"\s*\|\|\s*\(\s*!matches!\(\s*path,([^)]*)\)',
        concrete,
    )
    assert guard, "existing literal concrete-route dependency guard missing"
    routes = re.findall(r'"([^"]+)"', guard.group(1))
    assert set(routes) == {
        "/v1/conversations", "/v1/accounts", "/v1/preferences/reading",
        "/v1/preferences/ai", "/v1/preferences/send", "/v1/preferences/capabilities",
    }
    assert "Some(BoundReadEffects::for_existing_store(" in concrete
    handle = (ROOT / "read_trusted_startup_composition.rs").read_text()
    assert "std::ptr::eq(self, request.runtime)" in handle
    assert ".serve_concrete_owner_reads(method, raw_target, Some(request.fact), read)" in handle
