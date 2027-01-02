"""Same-crate private source composition; no public receiver or authority."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/read_combined_configured_dispatch.rs"


def test_dispatch_borrows_only_retained_pair_and_preserves_existing_verified_path():
    rust = MODULE.read_text()
    assert "impl PrivateCombinedReadRuntime" in rust
    assert "let (runtime, policy) = self.retained_pair()" in rust
    compact = "".join(rust.split())
    assert "runtime.serve_configured_raw_at(policy,method,raw_target,headers,now)" in compact
    assert "matchself.verify_private_configured_metadata(policy,method,raw_target,headers,now){Ok(bound)=>self.serve_private_configured_metadata(bound),Err(reply)=>reply,}" in compact
    assert "SystemTime::now()" in rust
    assert "AdmittedOwner" not in rust and "VerifiedCapabilityMask" not in rust
    assert "pub fn " not in rust
    assert ".open_read_runtime(" not in rust
    original = (ROOT / "rust/userio-read-store/src/read_configured_metadata.rs").read_text()
    completion = (ROOT / "rust/userio-read-store/src/read_configured_metadata_completion.rs").read_text()
    assert "ConfiguredMetadataTarget::from_raw(raw_target)" in original
    assert "current_identity(store)" in original
    assert "current_capabilities(store, inner)" in completion


def test_native_listener_stays_probe_only_and_no_new_export():
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    startup = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    lib = (ROOT / "rust/userio-read-store/src/lib.rs").read_text()
    assert "runtime.route(request.method().as_str(), request.url())" in main
    assert "unavailable_readiness()" in startup
    assert "serve_private_configured_request" not in main + startup + lib
