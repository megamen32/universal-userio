from pathlib import Path
import ast
from contextlib import nullcontext

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/wal_checkpoint_policy.rs"
STORE=ROOT/"src/universal_userio/store.py"


def checkpoint_method():
    tree=ast.parse(STORE.read_text())
    fn=next(x for x in ast.walk(tree) if isinstance(x,ast.FunctionDef)
            and x.name=="checkpoint_wal")
    scope={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy checkpoint policy>","exec"),scope)
    return scope["checkpoint_wal"]


class FakeConnection:
    def __init__(self,row):
        self.row=row
        self.statements=[]

    def execute(self,statement):
        self.statements.append(statement)
        return self

    def fetchone(self):
        return self.row


class FakeStore:
    def __init__(self,row):
        self._lock=nullcontext()
        self._connection=FakeConnection(row)


def test_native_fixed_statements_and_private_no_execution():
    source=MODULE.read_text()
    assert '"PRAGMA wal_checkpoint(PASSIVE)"' in source
    assert '"PRAGMA wal_checkpoint(TRUNCATE)"' in source
    assert "to_uppercase()" in source and "UnsupportedMode" in source
    assert "execute_batch(" not in source and ".execute(" not in source


def test_exact_legacy_mode_selection_and_tuple_mapping_fake_effect():
    call=checkpoint_method()
    for raw,mode in [(None,"PASSIVE"),("","PASSIVE"),("passive","PASSIVE"),
                     ("paſſive","PASSIVE"),("TrUnCaTe","TRUNCATE")]:
        for row,expected in [((1,-1,8),(1,-1,8)),(None,(0,0,0))]:
            store=FakeStore(row)
            assert call(store,raw)==expected
            assert store._connection.statements==["PRAGMA wal_checkpoint("+mode+")"]
    store=FakeStore((0,5,5))
    assert call(store)==(0,5,5)
    assert store._connection.statements==["PRAGMA wal_checkpoint(PASSIVE)"]
    for raw in ("FULL","RESTART"," PASSIVE","TRUNCATE ","PASSIVE;"):
        store=FakeStore(None)
        try:
            call(store,raw)
        except ValueError as exc:
            assert str(exc)=="unsupported WAL checkpoint mode"
        else:
            raise AssertionError("invalid mode admitted")
        assert store._connection.statements==[]



def test_checkpoint_policy_covers_exact_legacy_worker_modes():
    tree=ast.parse((ROOT/"src/universal_userio/search_index.py").read_text())
    modes=[node.args[0].value for node in ast.walk(tree)
           if isinstance(node,ast.Call) and isinstance(node.func,ast.Attribute)
           and node.func.attr=="checkpoint_wal" and len(node.args)==1
           and isinstance(node.args[0],ast.Constant)]
    assert set(modes)=={"PASSIVE","TRUNCATE"}
    source=MODULE.read_text()
    assert "row.unwrap_or((0, 0, 0))" in source
    assert "pragma_database_list" in source
