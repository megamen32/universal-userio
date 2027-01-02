"""Private configuration selection linkage only; never activate a receiver."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/read_combined_startup_selection.rs"


def test_existing_selectors_retained_as_one_private_unverified_selection():
    rust = MODULE.read_text()
    legacy = (ROOT / "src/universal_userio/runtime.py").read_text()
    assert legacy.index("service = build_service(environment)") < legacy.index('token = _required(environment, "USERIO_API_TOKEN")')
    assert re.search(r"select_from\(\s*read_current_process_startup,\s*select_current_process_auth_startup,?\s*\)", rust)
    assert "read: ProcessSelectedReadStartup" in rust
    assert "auth: SelectedAuthStartup" in rust
    assert "self.read.dependency_state()" in rust
    assert "InboundUnproved" in rust
    assert "pub fn " not in rust
    assert "open_read_runtime" not in rust
    assert "serve_private" not in rust


def test_native_listener_remains_probe_only():
    main = (ROOT / "rust/userio-native-server/src/main.rs").read_text()
    startup = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    assert "runtime.route(request.method().as_str(), request.url())" in main
    assert "unavailable_readiness()" in startup
    assert "read_combined_startup_selection" not in main + startup
    assert "select_current_process_read_and_auth_startup" not in main + startup
