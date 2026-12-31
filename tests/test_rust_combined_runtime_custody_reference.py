"""Private readonly runtime custody source; no activated listener."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/read_combined_runtime_custody.rs"


def test_reuses_exact_readonly_opener_and_retains_original_auth():
    rust = MODULE.read_text()
    startup = (ROOT / "rust/userio-read-store/src/read_process_startup.rs").read_text()
    assert "compose_process_read_runtime(&self)" in startup
    assert "ProcessSelectedReadAndAuth { read, auth } = self" in rust
    assert "read.open_read_runtime()" in "".join(rust.split())
    assert "runtime: NativeReadRuntimeHandle" in rust
    assert "auth: SelectedAuthStartup" in rust
    assert "ReadDependencyState::Unverified" in rust
    assert "Connection::open" not in rust
    assert "pub fn " not in rust
    assert "serve_private" not in rust and "verify_private" not in rust
    native = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    assert "open_combined_read_runtime" not in native
    assert "unavailable_readiness()" in native
