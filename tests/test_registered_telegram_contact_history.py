"""Existing has_contacted username path using the registered native contract."""
import tempfile
import unittest
from pathlib import Path
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contact_check import has_contacted
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT="telegram:123"
PEER="456"

class FixtureConnector:
    def __init__(self):
        self.calls=[]
        self.result={"peer_id":PEER,"name":"Fixture","username":"fixture_user"}
        self.error=None
        self.outgoing=False

    def capabilities(self):
        return ["contact.resolve","history.refresh"]

    def execute(self,request):
        self.calls.append(request)
        assert request["account_ref"]==ACCOUNT and request["version"]==1
        if request["operation"]=="contact.resolve":
            assert request["input"]=={"username":"fixture_user"}
            if self.error:
                return {"version":1,"request_id":request["request_id"],"ok":False,
                        "error":{"code":self.error}}
            result=self.result
        else:
            assert request["operation"]=="history.refresh"
            target=request["input"]
            messages=[]
            if self.outgoing:
                messages=[{"source":{"channel":"telegram","account_ref":ACCOUNT,
                    "conversation_id":target["conversation_id"],"peer_id":PEER,
                    "message_id":f"{ACCOUNT}|{PEER}:77","provider_message_id":"77",
                    "direction":"outgoing"},"author":{"id":"123","name":"Fixture owner"},
                    "text":"synthetic","at":100,"media":[]}]
            result={"messages":messages,"next_cursor":"","partial":True,
                    "more_stored":False,"page_limit":target["limit"]}
        return {"version":1,"request_id":request["request_id"],"ok":True,"result":result}


class LegacyTrap:
    def resolve_username(self,*args,**kwargs):
        raise AssertionError("registered account must not call QR resolver")


class RegisteredContactHistory(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store=SQLiteUserIOStore(Path(tmp.name)/"store.db")
        self.addCleanup(self.store.close)
        self.service=UserIOService(self.store,object(),object())
        self.store.register_account(account_id=ACCOUNT,provider="telegram",display_name="Fixture",
                                    can_read=True,can_reply=True,credential_ref="fixture-native")
        self.connector=FixtureConnector()
        self.service.connector_registry=ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.connector]})
        self.service.messenger_providers[ACCOUNT]=LegacyTrap()
        self.api=Messenger(self.store,self.service,self.store.owner())

    def check_contact(self,username="fixture_user"):
        return has_contacted(self.api,ACCOUNT,telegram_username=username,refresh=True,max_pages=1)

    def test_username_resolves_over_existing_v1_and_refreshes_native_history(self):
        result=self.check_contact()
        self.assertEqual([r["operation"] for r in self.connector.calls],["contact.resolve","history.refresh"])
        self.assertEqual(result["scope"]["identity"],"resolved_telegram_username")
        self.assertEqual(result["scope"]["peer_id"],PEER)
        self.assertEqual(result["status"],"UNKNOWN")
        self.assertFalse(result["coverage"]["exhausted"])
        self.assertFalse(result["provider_read_acknowledged"])
        self.assertEqual(self.store._connection.execute("SELECT count(*) FROM drafts").fetchone()[0],0)
        self.assertEqual(self.store._connection.execute("SELECT count(*) FROM messages").fetchone()[0],0)

    def test_exact_outgoing_history_still_proves_contacted(self):
        self.connector.outgoing=True
        result=self.check_contact()
        self.assertEqual(result["status"],"CONTACTED")
        self.assertEqual(result["evidence"][0]["provider_message_id"],"77")
        self.assertFalse(result["provider_read_acknowledged"])

    def test_foreign_or_mismatched_result_does_not_materialize_conversation(self):
        for result in ({"peer_id":PEER,"username":"other_user"},
                       {"peer_id":PEER,"username":"fixture_user","account_ref":"telegram:999"},
                       {"peer_id":"-1001","username":"fixture_user"}):
            self.connector.result=result
            check=self.check_contact()
            self.assertEqual(check["status"],"UNKNOWN")
            self.assertEqual(check["scope"]["identity"],"unresolved_telegram_username")
        self.assertTrue(self.connector.calls)
        self.assertEqual(self.store._connection.execute("SELECT count(*) FROM conversations").fetchone()[0],0)

    def test_generic_not_found_never_becomes_source_unoccupied_or_no_contact(self):
        self.connector.error="not_found"
        result=self.check_contact()
        self.assertEqual(result["status"],"UNKNOWN")
        self.assertEqual(result["reason"],"identity_provider_unavailable")
        self.assertEqual([r["operation"] for r in self.connector.calls],["contact.resolve"])

    def test_missing_or_ambiguous_capability_never_falls_back_to_qr(self):
        self.connector.capabilities=lambda:["history.refresh"]
        self.assertEqual(self.check_contact()["status"],"UNKNOWN")
        self.assertEqual(self.connector.calls,[])
        self.connector.capabilities=lambda:["contact.resolve","history.refresh"]
        other=FixtureConnector()
        self.service.connector_registry=ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.connector,other]})
        self.assertEqual(self.check_contact()["status"],"UNKNOWN")
        self.assertEqual(self.connector.calls+other.calls,[])

    def test_revoked_account_read_rejects_before_discovery(self):
        self.store._connection.execute("UPDATE provider_accounts SET can_read=0 WHERE id=?",(ACCOUNT,))
        self.store._connection.commit()
        with self.assertRaises(PermissionError):
            self.check_contact()
        self.assertEqual(self.connector.calls,[])

    def test_phone_is_never_a_username_lookup(self):
        for value in ("123456789","+123456789","t.me/fixture_user"):
            with self.assertRaises(ValueError):self.check_contact(value)
        self.assertEqual(self.connector.calls,[])

if __name__=="__main__":
    unittest.main()
