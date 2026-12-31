from pathlib import Path
import runpy
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
BASE=ROOT/"rust/userio-read-store/src/auth_base_schema.rs"
ADDITIVE=ROOT/"rust/userio-read-store/src/auth_additive_schema_migration.rs"


def test_real_grouped_init_uses_one_savepoint_for_existing_stage_operations():
    source=BASE.read_text()
    grouped=source.split("pub(crate) fn stage_auth_schema(",1)[1]
    grouped=grouped.split("#[cfg(test)]",1)[0]
    assert grouped.index("require_isolated(tx)?") < grouped.index("tx.savepoint()?")
    assert grouped.index("tx.savepoint()?") < grouped.index("apply_auth_base(&phase, present)?")
    assert grouped.index("apply_auth_base(&phase, present)?") < grouped.index("additive::preflight(&phase)?")
    assert grouped.index("additive::preflight(&phase)?") < grouped.index("additive::apply(&phase, plan)?")
    assert grouped.index("additive::apply(&phase, plan)?") < grouped.index("phase.commit()?")


def test_late_additive_schema_conflict_rolls_back_initial_create_block():
    base=runpy.run_path(str(ROOT/"tests/test_rust_auth_base_schema_reference.py"))
    add=runpy.run_path(str(ROOT/"tests/test_rust_auth_additive_schema_reference.py"))
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE api_tokens_task_mandate_idx(v TEXT)")
        before=base["snapshot"](db)
        db.execute("BEGIN")
        db.execute("SAVEPOINT auth_schema")
        for ddl in base["native_base_ddls"]():
            db.execute(ddl)
        try:
            for ddl in add["native_additions"]():
                # Already-current base columns are kept.
                if ddl.startswith("ALTER TABLE users ADD COLUMN auth_kind"):
                    continue
                if ddl.startswith("ALTER TABLE api_tokens ADD COLUMN") and not any(
                   ddl.endswith(value) for value in ("account_refs TEXT","mandate_id TEXT")):
                    continue
                db.execute(ddl)
        except sqlite3.OperationalError:
            db.execute("ROLLBACK TO auth_schema")
            db.execute("RELEASE auth_schema")
        else:
            raise AssertionError("late schema conflict must fail")
        assert base["snapshot"](db)==before
        db.rollback()
        assert base["snapshot"](db)==before
