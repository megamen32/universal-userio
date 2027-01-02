"""Feature-gated source bridge; no listener or deployed runtime is executed."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FACADE = ROOT / "rust/userio-read-store/src/native_raw_configured_transport.rs"


def test_feature_gated_actual_stream_custody_and_exact_private_dispatch():
    facade = FACADE.read_text()
    dispatch = FACADE.with_name("native_raw_configured_dispatch.rs").read_text()
    assert '#[path = "native_raw_configured_dispatch.rs"]\nmod configured_dispatch;' in facade
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    listener = (ROOT / "rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    assert "select_current_process_read_and_auth_startup()" in facade
    assert ".open_combined_read_runtime()" in facade
    assert "receive_configured_raw_request(stream)" in facade
    assert "std::ptr::eq(self, request.transport)" in facade
    assert "configured_metadata_target_supported(request.head.raw_target())" in facade
    assert "request.head.header_pairs().collect()" in facade
    assert "serve_private_configured_request(" in facade
    assert "AdmittedOwner" not in facade + dispatch and "VerifiedCapabilityMask" not in facade + dispatch
    assert "pub fn from_raw" not in facade + dispatch
    assert 'feature = "configured-metadata-transport"' in main
    assert '"--configured-metadata"' in main
    assert "configured_raw_listener::run(port)" in main
    assert "runtime.route(request.method().as_str(), request.url())" in main
    assert "TcpListener::bind" in listener and "runtime.receive_dispatch_request(&mut stream)" in listener
    assert "runtime.serve_dispatch_received(request)" in "".join(listener.split())
    assert listener.count("runtime.receive_dispatch_request(&mut stream)") == 1
    assert "receive_request(&mut stream)" not in listener
    assert "Connection: close" in listener and "Content-Length:" in listener
    assert "userio_native_server::route(request.method(), request.raw_target())" in listener
    assert "native-http" not in (ROOT / "rust/userio-native-server/Cargo.toml").read_text()
    manifest = (ROOT / "rust/userio-native-server/Cargo.toml").read_text()
    assert 'configured-metadata-transport = ["userio-read-store/raw-http-transport"]' in manifest
    assert "default =" not in manifest
