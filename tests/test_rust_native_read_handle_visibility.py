"""Check cross-crate read handle exposure without running or trusting a service."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
STORE = ROOT / "rust/userio-read-store/src"


def test_opaque_types_have_no_public_path_owner_or_ticket_constructor():
    lib = (STORE / "lib.rs").read_text()
    source = (STORE / "read_trusted_startup_composition.rs").read_text()
    for name in ("NativeReadRuntimeHandle", "NativeVerifiedReadRequest"):
        assert re.search(r"pub struct " + name + r"\b", source)
        declaration = source.split("pub struct " + name, 1)[1].split("}", 1)[0]
        assert not re.search(r"\bpub\s+", declaration)
        assert name in lib
        assert not re.search(
            r"#\[derive\([^)]*(?:Clone|Copy|Default)[^)]*\)\]\s*pub struct " + name,
            source,
        )
    assert re.search(r"fn bind_verified_request(?:<[^>]+>)?\(", source)
    assert not re.search(r"pub(?:\([^)]*\))? fn bind_verified_request", source)
    assert "pub fn compose_read_runtime(" not in source
    assert "pub fn into_read_runtime(" not in source
    assert re.search(r"pub fn serve_verified\(\s*&self,\s*request: Option<NativeVerifiedReadRequest<", source)
    assert not re.search(r"pub(?:\([^)]*\))? fn (?:service|store)\(", source)
    assert "NativeReadReply, NativeReadRuntimeHandle, NativeVerifiedReadRequest," in lib
    assert "std::ptr::eq(self, request.runtime)" in source
    assert "serve_concrete_owner_reads" in source
    assert "compile_fail" in source
