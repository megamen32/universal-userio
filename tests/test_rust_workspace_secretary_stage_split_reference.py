from pathlib import Path
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/workspace_secretary_base_schema.rs"
LEGACY=ROOT/"src/universal_userio/store.py"


def fixed_ddls():
    return [re.search(r'const '+name+r': &str = r#"(.*?)"#;',MODULE.read_text(),re.S).group(1)
            for name in ("WORKSPACE_TABLE","WORKSPACE_INDEX","SECRETARY_TABLE","SECRETARY_INDEX")]


def test_extracts_individual_stages_without_changing_original_grouped_order():
    source=MODULE.read_text()
    assert "pub(crate) fn stage_workspace_events_base_schema(" in source
    assert "pub(crate) fn stage_secretary_jobs_base_schema(" in source
    group=source.split("pub(crate) fn stage_workspace_secretary_base_schema(",1)[1]
    group=group.split("#[cfg(test)]",1)[0].split("}",1)[0]
    assert group.index("transaction.savepoint()?") < group.index("stage_workspace_events_in(&phase)?")
    assert group.index("stage_workspace_events_in(&phase)?") < group.index("stage_secretary_jobs_in(&phase)?")
    assert group.index("stage_secretary_jobs_in(&phase)?") < group.index("phase.commit()?")


def test_same_fixed_legacy_ddls_in_interleaved_stage_order():
    names=("workspace_events","workspace_events_user_seq_idx",
           "conversation_secretary_jobs","conversation_secretary_jobs_status_idx")
    legacy=LEGACY.read_text()
    ddls=fixed_ddls()
    for name,ddl in zip(names,ddls):
        expected=re.search(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS "+name+r"\b.*?;",legacy,re.S).group()
        assert ddl.replace("main.","")==expected
    with sqlite3.connect(":memory:") as db:
        db.execute("BEGIN")
        db.execute("SAVEPOINT workspace_stage")
        for ddl in ddls[:2]:
            db.execute(ddl)
        db.execute("RELEASE workspace_stage")
        assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name='conversation_secretary_jobs'").fetchone()==(0,)
        db.execute("CREATE TABLE toy_intervening(v TEXT)")
        db.execute("SAVEPOINT secretary_stage")
        for ddl in ddls[2:]:
            db.execute(ddl)
        db.execute("RELEASE secretary_stage")
        before=db.execute("SELECT name,type,sql FROM sqlite_schema ORDER BY name").fetchall()
        for ddl in ddls:
            db.execute(ddl)
        assert before==db.execute("SELECT name,type,sql FROM sqlite_schema ORDER BY name").fetchall()
        db.rollback()
        assert db.execute("SELECT count(*) FROM sqlite_schema").fetchone()==(0,)



def test_separate_savepoint_preserves_caller_on_late_conflict():
    source=MODULE.read_text()
    for name,operation in [("stage_workspace_events_base_schema","stage_workspace_events_in"),
                           ("stage_secretary_jobs_base_schema","stage_secretary_jobs_in")]:
        body=source.split("pub(crate) fn "+name+"(",1)[1].split("}",1)[0]
        assert body.index("require_isolated(transaction)?") < body.index("transaction.savepoint()?")
        assert body.index("transaction.savepoint()?") < body.index(operation+"(&phase)?")
        assert body.index(operation+"(&phase)?") < body.index("phase.commit()?")
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE conversation_secretary_jobs_status_idx(v TEXT)")
        db.execute("BEGIN")
        db.execute("SAVEPOINT workspace_stage")
        for ddl in fixed_ddls()[:2]:
            db.execute(ddl)
        db.execute("RELEASE workspace_stage")
        db.execute("SAVEPOINT secretary_stage")
        db.execute(fixed_ddls()[2])
        try:
            db.execute(fixed_ddls()[3])
        except sqlite3.OperationalError:
            db.execute("ROLLBACK TO secretary_stage")
            db.execute("RELEASE secretary_stage")
        else:
            raise AssertionError("conflicting index must fail")
        assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name='workspace_events'").fetchone()==(1,)
        assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name='conversation_secretary_jobs'").fetchone()==(0,)
        db.rollback()
        assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name='workspace_events'").fetchone()==(0,)
