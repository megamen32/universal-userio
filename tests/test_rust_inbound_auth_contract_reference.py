"""Existing configured ingress matching/gate on fictional local fixture values.

No server, listening socket, provider, archive receiver or ingest operation.
The registry and token file observations are synthetic, while Python's actual
registration and match functions run, including current outbound file lookup.
"""
import ast
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.agentcall_archive_wire import valid_registration
from universal_userio.inbound_connector import authenticate, registrations
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]


def fixture(tmp_path):
    a=tmp_path/"fictional-a"
    b=tmp_path/"fictional-b"
    a.write_text(" fixture-only-a\n")
    b.write_text("fixture-only-b")
    entries=[
        {"user_id":"fictional-a","account_ref":"fictional-passive","token_file":str(a)},
        {"user_id":"fictional-b","account_ref":"fictional-archive","token_file":str(b),
         "scope":"phone-archive-v1","source_node":"server-44","peer_refs":["phone:v1:"+"a"*64]},
    ]
    return a,b,entries


def test_actual_config_validation_and_cross_use_facts(tmp_path):
    a,b,entries=fixture(tmp_path)
    registry=SimpleNamespace(registrations={})
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"python","USERIO_INBOUND_CONNECTORS":"[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS":""},clear=True):
        store=SQLiteUserIOStore(":memory:")
        try:
            assert registrations(json.dumps(entries),"fixture-service",registry,store)==entries
            assert valid_registration(entries[1]) and not valid_registration(entries[0])
            invalid=[dict(entries[0],unexpected=True),dict(entries[1],peer_refs=[])]
            for entry in invalid:
                with pytest.raises(ValueError):
                    registrations(json.dumps([entry]),"fixture-service",registry,store)
            with pytest.raises(ValueError):
                registrations(json.dumps(entries),"fixture-only-a",registry,store)
            b.write_text("fixture-only-a")
            with pytest.raises(ValueError):
                registrations(json.dumps(entries),"fixture-service",registry,store)
            b.write_text("fixture-only-b")
            outbound=tmp_path/"fictional-outbound"
            outbound.write_text("fixture-only-b")
            registry.registrations={"fictional":[SimpleNamespace(_token_file=str(outbound))]}
            with pytest.raises(ValueError):
                registrations(json.dumps(entries),"fixture-service",registry,store)
            registry.registrations={}
            issued=PersonalTokens(store).create(store.owner().user_id,"fictional-reader",scope="read_only")
            b.write_text(issued["token"])
            with pytest.raises(ValueError):
                registrations(json.dumps(entries),"fixture-service",registry,store)
        finally:
            store.close()


def test_exact_current_match_and_existing_early_gate(tmp_path):
    a,b,entries=fixture(tmp_path)
    assert authenticate(entries,"Bearer fixture-only-a")==[entries[0]]
    assert authenticate(entries,"Bearer fixture-only-b")==[entries[1]]
    for header in ("bearer fixture-only-a","Bearer fixture-only-a ","Bearer фикстура",None):
        assert authenticate(entries,header)==[]
    # Execute only each unchanged early precondition, not the remaining
    # handler/ingest. Actual configured matching is used.
    tree=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
    for method in ("do_GET","do_PATCH","do_DELETE"):
        fn=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==method)
        gate=fn.body[0]
        assert isinstance(gate,ast.If) and ast.unparse(gate.test).startswith("authenticate(inbound_connectors,")
        fn.body=[gate]; fn.name="gate"; fn.decorator_list=[]
        ns={"authenticate":authenticate,"inbound_connectors":entries}
        exec(compile(ast.fix_missing_locations(ast.Module(body=[fn],type_ignores=[])),"<existing early inbound gate>","exec"),ns)
        replies=[]
        req=SimpleNamespace(headers={"Authorization":"Bearer fixture-only-a"},_reply=lambda status,body:replies.append((status,body)))
        ns["gate"](req)
        assert replies==[(403,{"error":"inbound_scope_denied"})]
    # Existing configured match branch distinguishes the passive route from
    # every other POST. Evaluate only its unchanged refusal condition.
    post=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="do_POST")
    branch=next(n for n in post.body if isinstance(n,ast.If) and ast.unparse(n.test)=="matches")
    refusal=branch.body[0]
    assert isinstance(refusal,ast.If) and "valid_registration" in ast.unparse(refusal.test)
    predicate=compile(ast.Expression(refusal.test),"<existing inbound POST refusal>","eval")
    for header,path,denied in [
        ("Bearer fixture-only-a","/v1/messages",False),
        ("Bearer fixture-only-a","/v1/conversations",True),
        ("Bearer fixture-only-b","/v1/messages",True),
    ]:
        assert eval(predicate,{"matches":authenticate(entries,header),"path":path,
                               "valid_registration":valid_registration})==denied
    b.write_text("fixture-only-a")
    assert len(authenticate(entries,"Bearer fixture-only-a"))==2


def test_current_file_uncertainty_is_deliberately_stricter_than_legacy(tmp_path):
    a, b, entries = fixture(tmp_path)
    b.unlink()
    assert authenticate(entries, "Bearer fixture-only-a") == [entries[0]]
    assert authenticate(entries, "Bearer fictional-unmatched") == []
    b.write_text("not a token")
    assert authenticate(entries, "Bearer fixture-only-a") == [entries[0]]
    # This fixture documents the conservative Rust departure. Only the
    # native source tests can actually execute the new classification.
    source = (ROOT / "rust/userio-core/src/inbound_auth_contract.rs").read_text()
    classifier = source.split("fn classify", 1)[1]
    assert classifier.index(".ok_or(InboundError::CredentialUnavailable)?") < classifier.index("InboundGate::NotMatched")
    assert classifier.index("secret(raw).ok_or(InboundError::CredentialConflict)?") < classifier.index("InboundGate::NotMatched")
