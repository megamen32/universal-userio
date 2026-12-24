"""Registered Telegram account contact resolution uses the verified connector."""
import os
from pathlib import Path
import subprocess
import tempfile

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class RetiredLegacy:
    touched = False

    def contact_resolution_status(self, _account):
        self.touched = True
        return {"resolvable":False,"reason":"connector_unreachable"}

    def resolve_contact(self, *_args, **_kwargs):
        self.touched = True
        raise AssertionError("retired connector must not be used by a registered account")


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    db, token, calls = root / "store.sqlite", root / "token", root / "invocations"
    token.write_text("synthetic-contact-token")
    store = SQLiteUserIOStore(db)
    legacy = RetiredLegacy()
    service = UserIOService(store, None, None, telegram_outbox=legacy)
    owner = store.owner().user_id
    account = "telegram:123"
    store.register_account(account_id=account, provider="telegram", display_name="Test owner",
                           can_read=True, can_reply=True, credential_ref="telegram-qr:fixture")
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=owner,
               USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token),
               USERIO_CONNECTOR_ADDR="127.0.0.1:0", USERIO_TEST_INVOCATIONS=str(calls),
               USERIO_TEST_CONTACT_RESOLVE="1")
    process = subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        assert address, process.stderr.read()
        connector = HttpConnector("http://" + address, token=token.read_text())
        service.connector_registry = ConnectorRegistry({(owner, account): [connector]})
        surface = UserIOMcpSurface(store, service)
        caps = surface.dispatch("userio.messenger.capabilities", {"account_ref":account})
        assert caps["first_contact"]["supported"] is True, caps["first_contact"]
        assert legacy.touched is False
        result = surface.dispatch("userio.contacts.resolve", {"account_ref":account,
                                                                 "identifier":"@synthetic_peer"})
        assert result.get("ok"), result
        assert result["peer"]["account_ref"] == account
        assert result["peer"]["peer_id"] == "99"
        assert result["peer"]["display_name"] == "Synthetic Contact"
        assert not legacy.touched
        for identifier, expected in (("nonexistent_peer","not_found"),
                                     ("invalid_peer","invalid_request"),
                                     ("provider_failure","unavailable")):
            failed=connector.execute({"version":1,"request_id":"negative-"+identifier,
                                      "operation":"contact.resolve","account_ref":account,
                                      "input":{"username":identifier}})
            assert not failed.get("ok") and failed["error"]["code"]==expected, failed
        before = calls.read_text()
        # Phone lookup/import is not a username lookup. Never fall back to legacy.
        assert not surface.dispatch("userio.contacts.resolve", {"account_ref":account,
                                                                   "identifier":"+19990000000"}).get("ok")
        wrong = connector.execute({"version":1,"request_id":"cross-account","operation":"contact.resolve",
                                   "account_ref":"telegram:456","input":{"username":"synthetic_peer"}})
        assert not wrong.get("ok") and wrong["error"]["code"]=="forbidden"
        assert calls.read_text() == before and not legacy.touched
        print("PASS: registered username resolve, exact peer, no legacy fallback or provider phone import")
    finally:
        process.terminate()
        process.wait(timeout=5)
