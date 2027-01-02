"""Reference actual Python startup path selection, no environment or effects."""
import ast
import json
from pathlib import Path
from typing import Mapping

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/read_startup_config.json"


def old_selection():
    module = ast.parse((ROOT / "src/universal_userio/runtime.py").read_text())
    required = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == "_required")
    main = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == "main")
    identity = next(n.value for n in main.body if isinstance(n, ast.Assign)
                    and any(isinstance(t, ast.Name) and t.id == "runtime_identity" for t in n.targets))
    assert isinstance(identity, ast.Call) and identity.func.id == "load_runtime_identity"
    assert len(identity.args) == 1
    db = next(n.value for n in main.body if isinstance(n, ast.Assign)
              and any(isinstance(t, ast.Name) and t.id == "database_warmup" for t in n.targets))
    assert isinstance(db, ast.Call) and db.func.id == "start_database_warmup"
    assert len(db.args) == 1
    env = {"Mapping": Mapping}
    exec(compile(ast.Module(body=[required], type_ignores=[]), "<existing required>", "exec"), env)
    return env, [compile(ast.Expression(call.args[0]), "<existing startup>", "eval")
                 for call in (db, identity)]


def test_native_read_startup_config_reference():
    env, (database, release) = old_selection()
    for case in json.loads(FIXTURE.read_text()):
        env["environment"] = {key: val for key, val in (
            ("USERIO_DB_PATH", case["database"]), ("USERIO_RELEASE_FILE", case["release"])
        ) if val is not None}
        try:
            actual_db = eval(database, env)
        except ValueError as err:
            assert str(err) == case["expected_error"], case["name"]
        else:
            assert case["expected_error"] is None
            assert actual_db == case["expected_database"]
            # Python Path("") is the working directory. Legacy loader rejects
            # that nonregular object; Rust explicitly avoids touching it.
            actual_release = eval(release, env)
            assert (actual_release or None) == case["expected_release"], case["name"]


def test_process_selection_uses_actual_legacy_nonsecret_source_only():
    tree = ast.parse((ROOT / "src/universal_userio/runtime.py").read_text())
    main = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "main")
    build = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "build_service")
    selected = main.body[0]
    assert isinstance(selected, ast.Assign)
    assert ast.unparse(selected.targets[0]) == "environment"
    assert ast.unparse(selected.value) == "os.environ"
    # Both the initial warmup and the actual service construction use the
    # same selected non-secret environment path; neither supplies owner trust.
    assignment = next(n for n in build.body if isinstance(n, ast.Assign)
                      and any(isinstance(t, ast.Name) and t.id == "store" for t in n.targets))
    assert ast.unparse(assignment.value) == "SQLiteUserIOStore(_required(environment, 'USERIO_DB_PATH'))"

    # Actual legacy expressions over synthetic dictionaries, never os.environ.
    test_native_read_startup_config_reference()
    # The exact path-selection implementation moved to the shared core.
    # Retain all original non-secret/absence guards, and verify that both
    # actual wrappers use that implementation without minting authority.
    source = (ROOT / "rust/userio-core/src/read_startup_paths.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert 'const DATABASE: &str = "USERIO_DB_PATH";' in production
    assert 'const RELEASE: &str = "USERIO_RELEASE_FILE";' in production
    assert "std::env::var_os(name)" in production
    assert "std::env::vars" not in production
    assert "select(DATABASE)" in production and "select(RELEASE)" in production
    store = (ROOT / "rust/userio-read-store/src/read_process_startup.rs").read_text()
    store = store.split("#[cfg(test)]\nmod tests", 1)[0]
    assert "select_read_startup_paths(&mut select)" in store
    assert "ReadDependencyState::Unverified" in store
    server = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    server = server.split("#[cfg(test)]", 1)[0]
    assert "read_current_process_startup()" in server
    assert all("AdmittedOwner::" not in s and "ReadStore::" not in s
               for s in (production, store, server))


def test_actual_selection_and_owned_readonly_path_metadata(tmp_path):
    import sqlite3
    # Actual legacy expressions over supplied synthetic deployment settings,
    # then a disposable SQLite read-only open. Legacy selection itself never
    # proves path custody or core schema readiness.
    db = tmp_path / "fixture.sqlite"
    with sqlite3.connect(db) as connection:
        connection.execute("CREATE TABLE fixture(value TEXT)")
    env, (database, release) = old_selection()
    env["environment"] = {"USERIO_DB_PATH": " fixture.sqlite ", "USERIO_RELEASE_FILE": ""}
    assert eval(database, env) == "fixture.sqlite"
    assert eval(release, env) == ""
    selected = tmp_path / eval(database, env)
    before = selected.stat()
    contents = selected.read_bytes()
    with sqlite3.connect(selected.as_uri() + "?mode=ro", uri=True) as connection:
        assert connection.execute("SELECT file FROM pragma_database_list WHERE name='main'").fetchone()[0] == str(selected)
        assert connection.execute("PRAGMA schema_version").fetchone()[0] > 0
        try:
            connection.execute("INSERT INTO fixture VALUES ('not allowed')")
        except sqlite3.OperationalError:
            pass
        else:
            raise AssertionError("read-only fixture accepted a write")
    after = selected.stat()
    assert (before.st_dev, before.st_ino) == (after.st_dev, after.st_ino)
    assert selected.read_bytes() == contents
    alias = tmp_path / "alias.sqlite"
    alias.symlink_to(selected)
    assert alias.is_symlink() and alias.lstat().st_ino != before.st_ino
    source = (ROOT / "rust/userio-read-store/src/read_trusted_startup_composition.rs").read_text()
    assert "ReadDependencyState::Unverified" in source
    assert "store_and_schema: matches!(&schema, Ok(facts) if facts.issues().is_empty())" in source
    assert "admission_boundary: false" in source and "same_store_read_effects: false" in source
    assert source.count("std::env::current_dir()") == 1
    assert "std::env::" not in source.replace("std::env::current_dir()", "") and "AdmittedOwner" not in source


def test_selected_core_schema_metadata_on_same_owned_queryonly_connection(tmp_path):
    import sqlite3
    from contextlib import closing
    from test_rust_core_read_schema_reference import fixture_database, reference_facts, readonly

    env, (database, release) = old_selection()
    for name, change, expected in [
        ("core.sqlite", "", []),
        ("missing.sqlite", "DROP TABLE user_preferences", [("missing_table", "user_preferences")]),
        ("malformed.sqlite", "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));",
         [("incompatible_table", "user_preferences")]),
    ]:
        path = tmp_path / name
        fixture_database(path, change)
        env["environment"] = {"USERIO_DB_PATH": f" {name} ", "USERIO_RELEASE_FILE": ""}
        assert eval(database, env) == name and eval(release, env) == ""
        before = path.read_bytes()
        with closing(readonly(tmp_path / eval(database, env))) as connection:
            connection.execute("PRAGMA query_only=ON")
            assert connection.execute("PRAGMA query_only").fetchone()[0] == 1
            assert Path(connection.execute("SELECT file FROM pragma_database_list WHERE name='main'").fetchone()[0]) == path.resolve()
            connection.execute("BEGIN")
            assert reference_facts(connection) == expected
            connection.commit()
            try:
                connection.execute("CREATE TEMP TABLE forbidden(value TEXT)")
            except sqlite3.OperationalError:
                pass
            else:
                raise AssertionError("query-only fixture accepted a temporary write")
        assert path.read_bytes() == before


def test_only_custody_checked_selection_reaches_production_path_open():
    base = ROOT / "rust/userio-read-store/src"
    dependencies = (base / "read_startup_dependencies.rs").read_text()
    composition = (base / "read_trusted_startup_composition.rs").read_text()
    # Existing direct fixture entry point cannot be called by runtime siblings.
    assert "#[cfg(test)]\npub(crate) fn open_read_dependencies" in dependencies
    header = dependencies.split("fn open_selected_read_dependencies", 1)[1].split("{", 1)[0]
    assert "paths: &ValidatedSelectedStartup" in header
    assert "path: &Path" not in header and "release: Option<&Path>" not in header
    assert "\nfn open_paths(" in dependencies
    selected = composition.split("struct ValidatedSelectedStartup", 1)[1].split("}", 1)[0]
    assert "pub " not in selected and "pub(" not in selected
    body = composition.split("fn compose_startup(", 1)[1].split("#[cfg(test)]", 1)[0]
    assert body.index("std::ptr::eq(selection, proof.selection)") < body.index("revalidate(config.database_path()")
    assert body.index("revalidate(config.database_path()") < body.index("ValidatedSelectedStartup {")
    assert body.index("ValidatedSelectedStartup {") < body.index("open_selected_read_dependencies(&paths)")
    assert body.index("open_selected_read_dependencies(&paths)") < body.index("PRAGMA query_only=ON")
    assert body.index("PRAGMA query_only=ON") < body.index("observe_selected_core_schema(&dependencies)")
    assert "store_and_schema: matches!(&schema, Ok(facts) if facts.issues().is_empty())" in body
    assert "admission_boundary: false" in body and "same_store_read_effects: false" in body


def test_validated_open_uses_sqlite_final_symlink_refusal(tmp_path):
    import shutil
    import sqlite3
    import subprocess
    import pytest

    dependencies = (ROOT / "rust/userio-read-store/src/read_startup_dependencies.rs").read_text()
    selected = dependencies.split("fn open_selected_read_dependencies", 1)[1].split("fn open_validated_readonly", 1)[0]
    actual = dependencies.split("fn open_validated_readonly", 1)[1].split("fn open_paths", 1)[0]
    assert "open_validated_readonly" in selected
    assert "rusqlite::version_number() < 3_031_000" in actual
    assert "OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW" in actual
    assert '"unix"' in actual and "Connection::open_with_flags_and_vfs(" in actual
    assert "ReadStore::open_read_only" not in actual

    # Reference the installed maintained SQLite CLI, which exposes the
    # same open flags. The Rust native fixture exercises the actual wrapper.
    cli = shutil.which("sqlite3")
    if cli is None:
        pytest.skip("SQLite CLI unavailable; native Rust test covers the opener")
    help_result = subprocess.run([cli, "-help"], capture_output=True, text=True, check=False)
    if "-nofollow" not in help_result.stdout + help_result.stderr:
        pytest.skip("SQLite CLI lacks nofollow option; native Rust test covers versions")
    db = tmp_path.resolve() / "fixture.sqlite"
    with sqlite3.connect(db) as connection:
        connection.execute("CREATE TABLE fixture(value TEXT)")
        connection.execute("INSERT INTO fixture VALUES('synthetic')")
    before = db.read_bytes()
    alias = db.with_name("substituted.sqlite")
    alias.symlink_to(db)

    def read(path, nofollow, query="SELECT value FROM fixture"):
        options = [cli, "-batch", "-readonly", "-vfs", "unix"]
        if nofollow:
            options.append("-nofollow")
        return subprocess.run(options + [str(path), query], capture_output=True, text=True, check=False)

    baseline = read(alias, False)
    assert baseline.returncode == 0 and baseline.stdout.strip() == "synthetic"
    assert read(alias, True).returncode != 0
    plain = read(db, True)
    assert plain.returncode == 0 and plain.stdout.strip() == "synthetic"
    assert read(db, True, "DELETE FROM fixture").returncode != 0
    assert db.read_bytes() == before


def test_native_process_opens_only_the_legacy_configured_read_store():
    base = ROOT / "rust/userio-read-store/src"
    process = (base / "read_process_startup.rs").read_text()
    composer = (base / "read_trusted_startup_composition.rs").read_text()
    server = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    assert "pub fn open_read_runtime(" in process
    signature = process.split("pub fn open_read_runtime(", 1)[1].split(")", 1)[0].strip().rstrip(",")
    assert signature == "self"
    assert "compose_process_read_runtime(&self)" in process
    assert "read_current_process_startup()" in server and "selection.open_read_runtime()" in server
    assert "compose_read_runtime(selection, Some(provenance))" in composer
    assert "inspect_path(&absolute)?" in composer
    assert "admission_boundary: false" in composer
    assert "unavailable_readiness()" in server
    # Existing public route policy remains unchanged; a successful open is
    # never owner authorization or an arbitrary request-configured open.
    assert "AdmittedOwner" not in server and "ReadStore::open_read_only" not in server
    assert "open_read_runtime(&self, " not in process
