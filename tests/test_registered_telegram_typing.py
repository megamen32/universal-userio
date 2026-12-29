"""Existing Messenger action through registered connector v1; synthetic only."""
import tempfile
import unittest
from pathlib import Path
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = "telegram:123"
PEER = "456"
SOURCE = f"{ACCOUNT}|{PEER}:77"


class Connector:
    def __init__(self, store):
        self.store = store
        self.calls = []
        self.mode = "accepted"

    def capabilities(self):
        return ["typing"]

    def execute(self, request):
        self.calls.append(request)
        envelope = request["input"]
        assert request["version"] == 1
        assert request["operation"] == envelope["action"] == "typing"
        assert request["account_ref"] == envelope["account_ref"] == ACCOUNT
        assert request["request_id"] == envelope["request_id"]
        assert envelope["peer_id"] == PEER and envelope["source_message_id"] == SOURCE
        assert envelope["thread_id"] == "70"
        row = self.store._connection.execute(
            "SELECT status,envelope FROM messenger_actions WHERE user_id=? AND id=? AND request_id=?",
            (envelope["user_id"], envelope["action_id"], envelope["request_id"])).fetchone()
        import json
        assert row["status"] == "sending" and json.loads(row["envelope"]) == envelope
        if self.mode == "lost":
            return {"version": 1, "request_id": request["request_id"], "ok": False,
                    "error": {"code": "unknown"}}
        if self.mode == "refused":
            return {"version": 1, "request_id": request["request_id"], "ok": False,
                    "error": {"code": "forbidden", "effect": "none"}}
        return {"version": 1, "request_id": request["request_id"], "ok": True, "effect": "accepted",
                "result": {"account_ref": ACCOUNT, "peer_id": PEER,
                    "receipt": {"ok": True, "account_id": ACCOUNT, "peer_id": PEER,
                        "thread_id": "70", "active": envelope["payload"]["active"],
                        "provider_read_acknowledged": False}}}


class RegisteredTyping(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.store = SQLiteUserIOStore(Path(self.tmp.name) / "store.db")
        self.addCleanup(self.store.close)
        service = UserIOService(self.store, object(), object())
        self.store.register_account(account_id=ACCOUNT, provider="telegram", display_name="Fixture",
                                   can_read=True, can_reply=True, credential_ref="fixture-native")
        self.conversation, _ = service.receive(InboxMessage(
            source="telegram", message_id=SOURCE, sender=PEER, body="fixture",
            received_at=100, direction="incoming", peer_id=PEER,
            conversation_kind="direct", provider_thread_id="70"),
            route_id="telegram", account_ref=ACCOUNT)
        self.connector = Connector(self.store)
        service.connector_registry = ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.connector]})
        self.messenger = Messenger(self.store, service, self.store.owner())

    def action(self, active, request_id):
        return self.messenger.safe_action(ACCOUNT, self.conversation, SOURCE, "typing",
                                          {"active":active}, request_id)

    def test_native_contract_start_cancel_and_same_action_replay(self):
        self.assertTrue(self.messenger.capabilities(ACCOUNT)["operations"]["typing"]["allowed"])
        snapshot = lambda: [tuple(row) for row in self.store._connection.execute(
            "SELECT * FROM messages WHERE user_id=? AND conversation_id=? ORDER BY message_id",
            (self.store.default_user_id,self.conversation))]
        before = snapshot()
        for active, request_id in ((True,"synthetic-typing-start"),(False,"synthetic-typing-stop")):
            result = self.action(active,request_id)
            self.assertEqual(result["status"],"accepted")
            self.assertIs(result["receipt"]["receipt"]["active"],active)
            self.assertIs(result["receipt"]["receipt"]["provider_read_acknowledged"],False)
            self.assertEqual(result["receipt"]["receipt"]["thread_id"],"70")
            self.assertEqual(self.action(active,request_id)["id"],result["id"])
        self.assertEqual(len(self.connector.calls),2)
        self.assertEqual(snapshot(),before)

    def test_lost_acceptance_never_replays(self):
        self.connector.mode = "lost"
        with self.assertRaises(Exception):
            self.action(True,"synthetic-typing-lost")
        with self.assertRaises(Exception):
            self.action(True,"synthetic-typing-lost")
        self.assertEqual(len(self.connector.calls),1)

    def test_explicit_presubmission_refusal_releases_core_claim(self):
        self.connector.mode = "refused"
        from universal_userio.contracts import DeliveryNotSubmittedError
        with self.assertRaises(DeliveryNotSubmittedError):
            self.action(True,"synthetic-typing-refused")
        self.connector.mode = "accepted"
        result = self.action(True,"synthetic-typing-refused")
        self.assertEqual(result["status"],"accepted")
        self.assertEqual(len(self.connector.calls),2)


if __name__ == "__main__":
    unittest.main()
