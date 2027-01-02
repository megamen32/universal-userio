import ast
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/store.py"


def observed_legacy_write_readback(source, account, peer, record, route=None, kind="direct"):
    fn = next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
              if isinstance(n, ast.FunctionDef) and n.name == "create_conversation")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.With))
    statements = fn.body[start:start+3]
    assert isinstance(statements[-1], ast.Assert)
    calls = []

    class FictionalObservation:
        def __enter__(self):
            return self

        def __exit__(self, *_):
            return False

        def execute(self, sql, args):
            calls.append((" ".join(sql.split()), args))

    def conversation(cid, *, user_id):
        assert (cid, user_id) == ("fictional-id", "fictional-owner")
        return record

    ns = {"source":source,"account_ref":account,"peer_id":peer,"conversation_kind":kind,
          "route_id":route,"user_id":"fictional-owner","conversation_id":"fictional-id",
          "message_key":"fictional-key","sender":"Fictional-Marker",
          "self":SimpleNamespace(_lock=nullcontext(),_connection=FictionalObservation(),conversation=conversation),
          "time":SimpleNamespace(time=lambda:17.5)}
    exec(compile(ast.Module(body=statements,type_ignores=[]),str(LEGACY),"exec"),ns)
    return ns["record"], calls


def test_legacy_readback_has_no_key_postcondition():
    wrong = {"id":"fictional-id","conversation_key":"other-fictional-key"}
    result,calls=observed_legacy_write_readback("local","","",wrong)
    assert result==wrong
    assert len(calls)==1 and calls[0][0].startswith("INSERT OR IGNORE")
    # The native conservative postcondition must not call this successful.


def test_telegram_update_parameters_are_exact_and_only_for_applicable_branch():
    record={"id":"fictional-id","conversation_key":"fictional-key"}
    result,calls=observed_legacy_write_readback("telegram","telegram:fictional","fictional-peer",record)
    assert result==record
    assert len(calls)==2
    assert calls[1] == ("UPDATE conversations SET account_ref=?,peer_id=?,conversation_kind=?,route_id=? WHERE user_id=? AND id=?",
                        ("telegram:fictional","fictional-peer","direct","telegram","fictional-owner","fictional-id"))
    for source, account, peer in [("telegram","","fictional-peer"),("telegram","telegram:fictional",""),("local","telegram:fictional","fictional-peer")]:
        assert len(observed_legacy_write_readback(source,account,peer,record)[1]) == 1


def test_absent_record_was_legacy_assert_failure():
    try:
        observed_legacy_write_readback("local","","",None)
    except AssertionError:
        pass
    else:
        raise AssertionError("legacy missing record must assert")
