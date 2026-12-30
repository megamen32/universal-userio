"""Existing has_contacted username path using the registered native contract."""
import json
import os
import tempfile
import unittest
from pathlib import Path
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contact_check import has_contacted
from universal_userio.contact_start import ContactStartError
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT="telegram:123"
PEER="456"
PROJECTION_FIXTURE=json.loads((Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/contact_projection_v1.json").read_text(encoding="utf-8"))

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

    def prepare_contact(self, request_id):
        return self.service.contact_starter.prepare(
            user_id=self.store.default_user_id, account_ref=ACCOUNT, identifier="@fixture_user",
            text="synthetic", request_id=request_id)

    def test_registered_first_contact_refuses_invalid_projection_before_materialization(self):
        for index, case in enumerate(PROJECTION_FIXTURE["cases"]):
            if case["expected"]["valid"]:
                continue
            with self.subTest(case=case["name"]):
                self.connector.result=case["result"]
                with self.assertRaises(ContactStartError):
                    self.prepare_contact(f"contact-fixture-{index:04}")
                self.assertEqual(self.store._connection.execute("SELECT count(*) FROM conversations").fetchone()[0],0)
                self.assertEqual(self.store._connection.execute("SELECT count(*) FROM drafts").fetchone()[0],0)
        self.assertTrue(self.connector.calls)
        self.assertTrue(all(row["operation"]=="contact.resolve" for row in self.connector.calls))

    def assert_contact_projection_is_shared_by_both_registered_consumers(self):
        for case in PROJECTION_FIXTURE["cases"]:
            with self.subTest(case=case["name"]):
                self.connector.result=case["result"]
                before=len(self.connector.calls)
                if case["expected"]["valid"]:
                    peer=self.service.contact_starter.resolve(
                        user_id=self.store.default_user_id, account_ref=ACCOUNT, identifier="@fixture_user")
                    self.assertEqual(peer.peer_id,case["expected"]["peer_id"])
                    self.assertEqual(peer.display_name,case["expected"]["display_name"])
                    self.assertEqual(peer.detail,{"username":case["expected"]["username"],"phone":""})
                else:
                    with self.assertRaises(ContactStartError):
                        self.service.contact_starter.resolve(
                            user_id=self.store.default_user_id, account_ref=ACCOUNT, identifier="@fixture_user")
                self.assertEqual([r["operation"] for r in self.connector.calls[before:]],["contact.resolve"])
                # Existing read-history boundary must use the same exact decision.
                before=len(self.connector.calls)
                checked=self.check_contact()
                if case["expected"]["valid"]:
                    self.assertEqual(checked["scope"]["identity"],"resolved_telegram_username")
                    self.assertEqual(checked["scope"]["peer_id"],case["expected"]["peer_id"])
                    self.assertEqual([r["operation"] for r in self.connector.calls[before:]],["contact.resolve","history.refresh"])
                else:
                    self.assertEqual(checked["scope"]["identity"],"unresolved_telegram_username")
                    self.assertEqual([r["operation"] for r in self.connector.calls[before:]],["contact.resolve"])

    def test_reference_contact_projection_is_shared_by_both_registered_consumers(self):
        self.assert_contact_projection_is_shared_by_both_registered_consumers()

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE")=="1", "compiled native gate not requested")
    def test_compiled_contact_projection_through_both_registered_consumers(self):
        import _userio_core
        self.service.connector_registry=ConnectorRegistry(
            {(self.store.default_user_id,ACCOUNT):[self.connector]},read_evaluator=_userio_core.evaluate)
        self.assert_contact_projection_is_shared_by_both_registered_consumers()

    def capability_core_response(self, request):
        self.assertEqual(request["operation"],"connector.normalize_capabilities")
        capabilities=self.connector.capabilities()
        self.assertEqual(request["input"],{"capabilities":capabilities})
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
            "result":{"valid":True,"capabilities":sorted(set(capabilities))}}).encode()

    def test_selected_core_success_is_used_by_both_registered_consumers(self):
        seen=[]
        def evaluate(raw):
            request=json.loads(raw)
            if request["operation"]=="connector.normalize_capabilities":
                return self.capability_core_response(request)
            self.assertEqual(request["operation"],"contact.telegram_projection")
            self.assertEqual(request["input"],{"account_ref":ACCOUNT,"requested_username":"fixture_user",
                "result":self.connector.result})
            seen.append(request)
            return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                "result":{"valid":True,"peer_id":PEER,"username":"fixture_user","display_name":"Fixture"}}).encode()
        self.service.connector_registry=ConnectorRegistry(
            {(self.store.default_user_id,ACCOUNT):[self.connector]},read_evaluator=evaluate)
        peer=self.service.contact_starter.resolve(
            user_id=self.store.default_user_id, account_ref=ACCOUNT, identifier="@fixture_user")
        self.assertEqual(peer.peer_id,PEER)
        self.assertEqual(peer.display_name,"Fixture")
        checked=self.check_contact()
        self.assertEqual(checked["scope"]["identity"],"resolved_telegram_username")
        self.assertEqual(checked["scope"]["peer_id"],PEER)
        self.assertEqual(len(seen),2)
        self.assertEqual([row["operation"] for row in self.connector.calls],
                         ["contact.resolve","contact.resolve","history.refresh"])

    def test_selected_core_failure_never_falls_back_at_either_contact_boundary(self):
        valid={"valid":True,"peer_id":PEER,"username":"fixture_user","display_name":"Fixture"}
        for mode in ("reject","exception","malformed","wrong_id","foreign_peer","wrong_type","extra"):
            seen=[]
            def evaluate(raw):
                request=json.loads(raw)
                if request["operation"]=="connector.normalize_capabilities":
                    return self.capability_core_response(request)
                seen.append(request)
                self.assertEqual(request["operation"],"contact.telegram_projection")
                self.assertEqual(request["input"],{"account_ref":ACCOUNT,"requested_username":"fixture_user",
                    "result":self.connector.result})
                if mode=="exception":
                    raise RuntimeError("fixture-private")
                if mode=="malformed":
                    return b"not-json"
                result=dict(valid)
                if mode=="reject":
                    result={"valid":False}
                if mode=="foreign_peer":
                    result["peer_id"]="999"
                if mode=="wrong_type":
                    result["peer_id"]=456
                if mode=="extra":
                    result["account_id"]="telegram:999"
                envelope={"version":1,"request_id":request["request_id"],"ok":True,"result":result}
                if mode=="wrong_id":
                    envelope["request_id"]+="x"
                return json.dumps(envelope).encode()
            self.service.connector_registry=ConnectorRegistry(
                {(self.store.default_user_id,ACCOUNT):[self.connector]},read_evaluator=evaluate)
            self.connector.calls.clear()
            with self.subTest(mode=mode):
                with self.assertRaises(ContactStartError):
                    self.prepare_contact("contact-reject-0001")
                self.assertEqual(self.check_contact()["scope"]["identity"],"unresolved_telegram_username")
                self.assertEqual(len(seen),2)
                self.assertEqual([r["operation"] for r in self.connector.calls],["contact.resolve","contact.resolve"])
                self.assertEqual(self.store._connection.execute("SELECT count(*) FROM conversations").fetchone()[0],0)
                self.assertEqual(self.store._connection.execute("SELECT count(*) FROM drafts").fetchone()[0],0)

    def test_generic_not_found_never_becomes_source_unoccupied_or_no_contact(self):
        self.connector.error="not_found"
        result=self.check_contact()
        self.assertEqual(result["status"],"UNKNOWN")
        self.assertEqual(result["reason"],"identity_provider_unavailable")
        self.assertEqual([r["operation"] for r in self.connector.calls],["contact.resolve"])

    def test_missing_or_ambiguous_capability_never_falls_back_to_qr(self):
        self.connector.capabilities=lambda:["history.refresh"]
        self.assertEqual(self.check_contact()["status"],"UNKNOWN")
        with self.assertRaises(ContactStartError):
            self.prepare_contact("contact-no-capability")
        self.assertEqual(self.connector.calls,[])
        self.connector.capabilities=lambda:["contact.resolve","history.refresh"]
        other=FixtureConnector()
        self.service.connector_registry=ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.connector,other]})
        self.assertEqual(self.check_contact()["status"],"UNKNOWN")
        with self.assertRaises(ContactStartError):
            self.prepare_contact("contact-ambiguous")
        self.assertEqual(self.connector.calls+other.calls,[])
        self.assertEqual(self.store._connection.execute("SELECT count(*) FROM conversations").fetchone()[0],0)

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
