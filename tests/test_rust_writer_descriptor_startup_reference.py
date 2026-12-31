"""Dedicated dormant writer descriptor source; no real filesystem/DB open."""
from pathlib import Path
import ast

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-read-store/src/writer_startup_descriptor.rs"


def test_exact_legacy_selected_path_and_no_sqlite_writer_activation():
    legacy = ast.parse((ROOT / "src/universal_userio/runtime.py").read_text())
    fn = next(node for node in legacy.body if isinstance(node, ast.FunctionDef) and node.name == "build_service")
    assert "SQLiteUserIOStore(_required(environment, 'USERIO_DB_PATH'))" in ast.unparse(fn)
    source = MODULE.read_text()
    assert 'std::env::var_os("USERIO_DB_PATH")' in source
    assert "ReadStartupPaths::parse" in source and "absolute_selection" in source
    assert "libc::geteuid()" in source and "libc::getegid()" in source
    assert "libc::openat(" in source and "libc::O_NOFOLLOW" in source
    assert "libc::O_RDWR" in source and "libc::O_DIRECTORY" in source
    assert "libc::O_CREAT" not in source and "libc::O_TRUNC" not in source
    assert "descriptor.metadata()" in source and "inspect_path(" in source
    assert "Connection::open" not in source and "sqlite3_open" not in source
    assert "pub fn " not in source and "AdmittedOwner" not in source
    assert "impl Write for" not in source and "impl Deref for" not in source and "impl std::io::Write" not in source
    assert "ReadStartupDependency" not in source
    native = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    assert "writer_startup_descriptor" not in native
    assert "unavailable_readiness()" in native
