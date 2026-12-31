"""Selected registered profile caller, fake connector and store only."""
import json
from types import SimpleNamespace
import pytest

from universal_userio.connector_source import open_person

PEER = "604"
ACCOUNT = "telegram:fixture"
OWNER = "fixture-owner"


def invoke(profile, *, peer=PEER, selected=True, result=None):
    calls, ingested, operations = [], [], []

    def provider(owner, account, operation, payload):
        calls.append((owner, account, operation, payload))
        return {"profile": profile}

    def evaluate(raw):
        request = json.loads(raw)
        operations.append((request["operation"], request["input"]))
        data = request["input"]
        assert request["operation"] == "connector.validate_person_profile"
        good = (data["profile_kind"] == "user" and str(data["profile_id"]) == data["peer_ref"])
        return json.dumps({"version":1,"request_id":request["request_id"], "ok":True,
                           "result":{"valid":good} if result is None else result}).encode()

    def ensure(source, name, **scope):
        ingested.append((source, name, scope))
        return {"id":"fixture-conversation"}

    store = SimpleNamespace(_core_read_evaluator=evaluate if selected else None,
                            ensure_contact_conversation=ensure)
    api = SimpleNamespace(user=OWNER, store=store, _account=lambda account:{"provider":"telegram"})
    try:
        value = open_person(api, SimpleNamespace(execute=provider), ACCOUNT, peer)
        error = None
    except KeyError as exc:
        value, error = None, exc.args[0]
    return value, error, calls, ingested, operations


@pytest.mark.parametrize("provider_id", [604, "604"])
def test_selected_profile_readback_uses_bound_provider_then_core_and_preserves_name(provider_id):
    profile = {"id":provider_id, "kind":"user", "name":"fictional display name", "username":"fictional-username",
               "private_metadata":"fictional metadata"}
    result, error, calls, ingested, operations = invoke(profile)
    assert error is None and result == {"conversation_id":"fixture-conversation", "peer_ref":PEER}
    assert calls == [(OWNER,ACCOUNT,"profile",{"peer_ref":PEER})]
    assert operations == [("connector.validate_person_profile",{"peer_ref":PEER,"profile_kind":"user",
                                                                "profile_id":provider_id})]
    assert ingested == [("telegram","fictional display name",{"user_id":OWNER,"account_ref":ACCOUNT,
                            "peer_id":PEER,"route_id":"telegram"})]
    assert "fictional display name" not in json.dumps(operations)
    assert "fictional metadata" not in json.dumps(operations)
    legacy, _, _, legacy_ingest, legacy_ops = invoke(profile,selected=False)
    assert legacy == result and legacy_ingest == ingested and legacy_ops == []


@pytest.mark.parametrize("peer", ["0","-604","+604","0604","６０４","12345678901234567890"])
def test_invalid_person_target_never_calls_provider(peer):
    value,error,calls,ingested,operations = invoke({"id":604,"kind":"user"},peer=peer)
    assert (value,error,calls,ingested,operations)==(None,"conversation_not_found",[],[],[])


@pytest.mark.parametrize("profile", [
    {"id":605,"kind":"user"}, {"id":"604","kind":"channel"},
    {"id":True,"kind":"user"}, {"id":604.0,"kind":"user"},
    {"id":"604.0","kind":"user"}, {"id":604,"kind":{}}, {},
])
def test_mismatching_profile_never_creates_conversation(profile):
    for selected in (True,False):
        value,error,calls,ingested,operations = invoke(profile,selected=selected)
        assert value is None and error=="conversation_not_found" and not ingested
        assert calls == [(OWNER,ACCOUNT,"profile",{"peer_ref":PEER})]


def test_wrong_or_malformed_native_readback_is_refusal_and_never_falls_back():
    for result in ({"valid":False},{"valid":1},{"valid":True,"unexpected":True}):
        value,error,calls,ingested,operations=invoke({"id":604,"kind":"user"},result=result)
        assert value is None and error=="conversation_not_found" and not ingested
        assert calls == [(OWNER,ACCOUNT,"profile",{"peer_ref":PEER})]
        assert len(operations)==1
    # A true evaluator alone never substitutes a foreign raw provider identity.
    value,error,_,ingested,_=invoke({"id":605,"kind":"user"},result={"valid":True})
    assert value is None and error=="conversation_not_found" and not ingested
