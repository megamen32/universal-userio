"""The existing registered VK history path uses the selected native request."""
import pytest

from universal_userio import account_connections as accounts
from universal_userio import rust_core_binding as binding
from universal_userio.channels.vk_personal import VKPersonalReader, VKPermissionDenied
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.vk_history_connector import VKHistoryConnector

TOKEN = "fixture-vk-token"
ACCOUNT = "vk:42"
PEER = 111
ROWS = [
    {"id": n, "peer_id": PEER, "from_id": 7, "out": 0, "date": 1700000000 + n,
     "text": f"synthetic {n}"}
    for n in (5, 4, 3)
]


def configured(tmp_path, monkeypatch, reader, *, actual=42):
    store = SQLiteUserIOStore(tmp_path / "fixture.sqlite")
    owner = store.owner().user_id
    store.register_account(account_id=ACCOUNT, provider="vk", display_name="fixture",
                           can_read=True, can_reply=False, credential_ref="connector:fixture")
    service = UserIOService(store, None, None)
    seed = accounts.vk_personal_message(account_id=ACCOUNT, peer_id=PEER,
                                         row=ROWS[-1], reconciled=True)
    chat, _ = service.receive(seed, route_id="vk", account_ref=ACCOUNT)
    loads, python_requests = [], []
    def load(_self, reference, *, user_id, provider):
        loads.append((reference, user_id, provider))
        return {"kind": "personal", "account_id": ACCOUNT, "user_id": owner,
                "vk_user_id": "42", "access_token": TOKEN}
    def python_request(_self, method, kwargs, **_):
        python_requests.append((method, kwargs))
        if method != "users.get":
            pytest.fail("Legacy transport ran for selected native history")
        return [{"id": actual}]
    monkeypatch.setattr(accounts.ConnectorSecrets, "load", load)
    monkeypatch.setattr(VKPersonalReader, "_request", python_request)
    monkeypatch.setattr(binding, "native_vk_history_reader_for", lambda _: reader, raising=False)
    connector = VKHistoryConnector(store, service, owner, ACCOUNT)
    request = {"version": 1, "request_id": "fixture", "operation": "history.refresh",
               "account_ref": ACCOUNT, "input": {"conversation_id": chat, "limit": 2, "cursor": ""}}
    return connector, request, loads, python_requests, owner


def test_native_history_keeps_existing_owner_peer_cursor_and_identity(tmp_path, monkeypatch):
    calls = []
    def native(*args):
        calls.append(args)
        return {"response": {"items": ROWS}}
    connector, request, loads, python_requests, owner = configured(tmp_path, monkeypatch, native)
    assert connector.execute({**request, "account_ref": "vk:foreign"})["error"]["code"] == "invalid_request"
    foreign_chat = {**request, "input": {**request["input"], "conversation_id": "foreign"}}
    assert connector.execute(foreign_chat)["error"]["code"] == "not_found"
    assert not calls and not loads and not python_requests
    page = connector.execute(request)["result"]
    assert [row["source"]["provider_message_id"] for row in page["messages"]] == ["4", "5"]
    assert page["page_limit"] == 2 and page["next_cursor"]
    assert calls == [(TOKEN, PEER, 3, 0)]
    assert loads == [("connector:fixture", owner, "vk")]
    assert python_requests == [("users.get", {})]


def test_wrong_actual_provider_identity_never_requests_history(tmp_path, monkeypatch):
    calls = []
    connector, request, _, python_requests, _ = configured(
        tmp_path, monkeypatch, lambda *args: calls.append(args), actual=43)
    with pytest.raises(ValueError, match="identity conflict"):
        connector.execute(request)
    assert not calls and python_requests == [("users.get", {})]


@pytest.mark.parametrize("answer,error", [
    ({"error": {"error_code": 15}}, VKPermissionDenied),
    ({"error": {"error_code": 6}}, RuntimeError),
    ({"response": {"items": None}}, RuntimeError),
    (RuntimeError("fixture unavailable"), RuntimeError),
])
def test_native_failures_do_not_fall_back(tmp_path, monkeypatch, answer, error):
    calls = []
    def native(*args):
        calls.append(args)
        if isinstance(answer, Exception):
            raise answer
        return answer
    connector, request, _, python_requests, _ = configured(tmp_path, monkeypatch, native)
    with pytest.raises(error):
        connector.execute(request)
    assert calls == [(TOKEN, PEER, 3, 0)]
    assert python_requests == [("users.get", {})]
