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
    source = (ROOT / "rust/userio-read-store/src/read_process_startup.rs").read_text()
    production = source.split("#[cfg(test)]", 1)[0]
    assert 'const DATABASE: &str = "USERIO_DB_PATH";' in production
    assert 'const RELEASE: &str = "USERIO_RELEASE_FILE";' in production
    assert "std::env::var_os(name)" in production
    assert "std::env::vars" not in production
    assert "select(DATABASE)" in production and "select(RELEASE)" in production
    assert "ReadDependencyState::Unverified" in production
    assert "AdmittedOwner::" not in production and "ReadStore::" not in production
