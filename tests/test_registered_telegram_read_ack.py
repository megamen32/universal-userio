"""Human read watermark migration, fake connector only."""
import tempfile
import unittest
from pathlib import Path
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT="telegram:123"
PEER="456"
SOURCE=f"{ACCOUNT}|{PEER}:77"

class Fake:
    def __init__(self):
        self.calls=[]
        self.enabled=True
        self.override={}
    def capabilities(self):
        return ["read.ack"] if self.enabled else []
    def execute(self,request):
        self.calls.append(request)
        assert request["operation"]=="read.ack" and request["account_ref"]==ACCOUNT
        target=request["input"]
        assert target["peer_ref"]==PEER and target["message_id"]==SOURCE
        assert target["max_id"]==77
        result={"account_ref":ACCOUNT,"peer_ref":PEER,"max_id":77,
                "read_inbox_max_id":77,"provider_read_acknowledged":True}
        result.update(self.override)
        return {"version":1,"request_id":request["request_id"],"ok":True,
                "effect":"accepted","result":result}

class Legacy:
    def __init__(self):self.calls=[]
    def acknowledge(self,**kwargs):self.calls.append(kwargs)

class RegisteredRead(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory();self.addCleanup(tmp.cleanup)
        self.store=SQLiteUserIOStore(Path(tmp.name)/"store.db");self.addCleanup(self.store.close)
        self.legacy=Legacy()
        self.service=UserIOService(self.store,object(),object(),telegram_outbox=self.legacy)
        self.store.register_account(account_id=ACCOUNT,provider="telegram",display_name="Fixture",
                                   can_read=True,can_reply=True,credential_ref="fixture-native")
        self.conversation,_=self.service.receive(InboxMessage(
            source="telegram",message_id=SOURCE,sender=PEER,body="synthetic",
            received_at=100,direction="incoming",peer_id=PEER,conversation_kind="direct"),
            route_id="telegram",account_ref=ACCOUNT)
        self.native=Fake()
        self.service.connector_registry=ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.native]})

    def read(self,automatic=True):
        return self.service.read_conversation(conversation_id=self.conversation,message_id=SOURCE,automatic=automatic)

    def seen(self):
        return self.store._connection.execute("SELECT seen_at FROM messages WHERE message_id=?",(SOURCE,)).fetchone()[0]

    def test_registered_human_read_moves_native_watermark_before_local_ack(self):
        result=self.read()
        self.assertEqual(result,{"changed":1,"provider_acknowledged":True})
        self.assertEqual(len(self.native.calls),1)
        self.assertEqual(self.legacy.calls,[])
        self.assertIsNotNone(self.seen())

    def test_passive_and_stealth_read_never_send_ack(self):
        api=Messenger(self.store,self.service,self.store.owner())
        api.history(ACCOUNT,self.conversation)
        self.store.set_user_preference("auto_read","false")
        self.assertEqual(self.read()["skipped"],"stealth")
        self.assertEqual(self.native.calls,[])
        self.assertEqual(self.legacy.calls,[])
        self.assertIsNone(self.seen())
        self.assertTrue(self.read(automatic=False)["provider_acknowledged"])
        self.assertEqual(len(self.native.calls),1)

    def test_bad_or_missing_native_receipt_does_not_mark_local_or_fall_back(self):
        for override in ({"account_ref":"telegram:999"},{"peer_ref":"999"},
                         {"max_id":76},{"read_inbox_max_id":76},{"provider_read_acknowledged":False}):
            self.native.override=override
            with self.assertRaises(Exception):self.read()
            self.assertIsNone(self.seen())
            self.assertEqual(self.legacy.calls,[])
        self.native.enabled=False
        with self.assertRaises(Exception):self.read()
        self.assertIsNone(self.seen())
        self.assertEqual(self.legacy.calls,[])

    def test_unregistered_legacy_route_preserved(self):
        self.service.connector_registry=ConnectorRegistry({})
        self.assertTrue(self.read()["provider_acknowledged"])
        self.assertEqual(self.legacy.calls,[{"account_ref":ACCOUNT,"chat_id":PEER,"message_id":"77"}])
        self.assertEqual(self.native.calls,[])

if __name__=="__main__":
    unittest.main()
