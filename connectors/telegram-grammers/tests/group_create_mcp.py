"""Offline UserIO MCP -> registered Rust owner -> mock MTProto -> receipt."""
import os
import re
from pathlib import Path
import subprocess
import tempfile
from contextlib import closing, contextmanager

from universal_userio.adapters import TelegramQrHttpOutbox
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_catalog import TOOL_SPECS
from universal_userio.messenger import Messenger
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = "telegram:123"
CREATE_CHAT = "92ceddd4"
GET_FULL_CHAT = "aeb00b34"


@contextmanager
def connector_process(root, store):
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(root / "store.sqlite"),
               USERIO_CONNECTOR_USER=store.owner().user_id, USERIO_CONNECTOR_ACCOUNT=ACCOUNT,
               USERIO_CONNECTOR_TOKEN_FILE=str(root / "token"), USERIO_CONNECTOR_ADDR="127.0.0.1:0",
               USERIO_TEST_GROUP_CREATE="1", USERIO_TEST_GROUP_CREATE_MODE=str(root / "mode"), USERIO_TEST_INVOCATIONS=str(root / "invocations"))
    with subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]], stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, env=env) as process:
        try:
            address = process.stdout.readline().strip()
            assert address, process.stderr.read()
            yield HttpConnector("http://" + address, token=(root / "token").read_text())
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def fixture_request(title, request_id, participant):
    return {"account_ref": ACCOUNT, "operation": "group_create", "request_id": request_id,
            "payload": {"title": title, "participant_ids": [participant]}}


def offline_test(root):
    def unreachable(*_args, **_kwargs):
        raise ConnectionRefusedError()

    legacy = TelegramQrHttpOutbox("http://127.0.0.1:1", "fixture-token", probe=unreachable)
    with closing(SQLiteUserIOStore(root / "store.sqlite")) as store:
        store.register_account(account_id=ACCOUNT, provider="telegram", display_name="Fixture owner",
                               can_read=True, can_reply=True, credential_ref="telegram-qr:fixture")
        service = UserIOService(store, None, None, telegram_outbox=legacy)
        surface = UserIOMcpSurface(store, service)

        def call(name, args):
            return surface.dispatch("userio.messenger." + name, args, principal=store.owner())

        def create(args):
            response = call("telegram_admin.create", args)
            assert response["ok"], response
            return response["action"]

        def status(action):
            response = call("get", {"action_id": action["id"]})
            assert response["ok"], response
            return response["action"]

        def calls():
            return (root / "invocations").read_text().splitlines()

        assert not call("capabilities", {"account_ref": ACCOUNT})["telegram_admin"]["supported"]
        legacy._resolution_status.clear()
        def unreadable(*_args, **_kwargs):
            raise TimeoutError()
        legacy._probe = unreadable
        assert call("capabilities", {"account_ref": ACCOUNT})["telegram_admin"]["allowed"]
        spec = next(spec for spec in TOOL_SPECS if spec.name == "userio.messenger.telegram_admin.create")
        pattern = spec.input_schema["properties"]["payload"]["oneOf"][0]["properties"]["participant_ids"]["items"]["pattern"]
        assert re.fullmatch(pattern, "@fixture_peer") and re.fullmatch(pattern, "99")
        assert not re.fullmatch(pattern, "fixture_peer")
        complete_request = fixture_request("Fixture group", "fixture-group-create-01", "@fixture_peer")
        partial_request = fixture_request("Fixture partial", "fixture-group-create-02", "99")
        unknown_request = fixture_request("Fixture lost result", "fixture-group-create-03", "@fixture_peer")

        with connector_process(root, store) as connector:
            service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [connector]})
            caps = call("capabilities", {"account_ref": ACCOUNT})["telegram_admin"]
            assert caps["supported"] and caps["allowed"] and caps["actions"] == ["group_create"]
            complete = create(complete_request)
            assert complete["status"] == "accepted"
            assert complete["receipt"]["result"]["participant_ids"] == ["99"]
            assert complete["receipt"]["result"]["missing_invitees"] == []
            assert calls().count(CREATE_CHAT) == calls().count(GET_FULL_CHAT) == 1
            assert create(complete_request) == complete
            assert calls().count(CREATE_CHAT) == 1
            assert any(row["peer_id"] == "-51" and row["account_ref"] == ACCOUNT
                       for row in store.conversations(user_id=store.owner().user_id))
            partial = create(partial_request)
            assert partial["status"] == "sending" and partial["receipt"]["status"] == "unknown"
            verified = status(partial)
            assert verified["receipt"]["status"] == "partial"
            assert verified["receipt"]["result"]["missing_invitees"] == ["99"]
            unknown = create(unknown_request)
            assert unknown["status"] == "sending" and unknown["receipt"]["status"] == "unknown"
            assert calls().count(CREATE_CHAT) == 3

        with connector_process(root, store) as connector:
            service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [connector]})
            assert status(unknown) == unknown
            assert create(unknown_request) == unknown
            assert create(complete_request) == complete
            assert calls().count(CREATE_CHAT) == 3
            # A direct connector replay also hits its own journal after restart.
            result = connector.execute({"version": 1, "account_ref": ACCOUNT, "operation": "group_create",
                                        "request_id": unknown["id"], "input": {"phase": "execute",
                                        "payload": unknown["envelope"]["payload"]}})
            assert result["ok"] and result["result"]["status"] == "unknown"
            assert calls().count(CREATE_CHAT) == 3

            rpc_request = fixture_request("Fixture group", "fixture-group-create-04", "@fixture_peer")
            (root / "mode").write_text("rpc-refusal")
            refused = call("telegram_admin.create", rpc_request)
            assert refused["error"] == "provider_not_submitted", refused
            assert refused["rpc_error"] == "USER_PRIVACY_RESTRICTED"
            assert calls().count(CREATE_CHAT) == 4
            (root / "mode").write_text("normal")
            assert create(rpc_request)["status"] == "accepted"
            assert calls().count(CREATE_CHAT) == 5

            prepare_request = fixture_request("Fixture group", "fixture-group-create-05", "@fixture_peer")
            # Prepare the durable action first, then fail its execute-time revalidation.
            proposed = Messenger(store, service, store.owner())._prepare_telegram_admin(**prepare_request)
            (root / "mode").write_text("prepare-fails")
            not_submitted = call("telegram_admin.create", prepare_request)
            assert not_submitted["error"] == "provider_not_submitted", not_submitted
            assert status(proposed)["status"] == "proposed"
            assert calls().count(CREATE_CHAT) == 5
            assert create(prepare_request)["status"] == "accepted"
            assert calls().count(CREATE_CHAT) == 6

            # Exact peer ID and title are insufficient without actual membership.
            wrong_members = fixture_request("Fixture group", "fixture-group-create-06", "99")
            (root / "mode").write_text("wrong-members")
            pending = create(wrong_members)
            assert pending["status"] == "sending" and pending["receipt"]["status"] == "unknown"
            (root / "mode").write_text("normal")
            assert status(pending)["status"] == "accepted"
            assert calls().count(CREATE_CHAT) == 7


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "token").write_text("fixture-token")
        offline_test(root)
    print("PASS: MCP group creation, RPC refusal and retry, second prepare failure, username schema, and legacy readiness")
