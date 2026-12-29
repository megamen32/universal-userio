"""Actual registered discovery boundary, no providers or network."""
import json
import os
from pathlib import Path
import unittest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry

CASES = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/connector_capability_v1.json").read_text(encoding="utf-8"))["cases"]


class FixtureConnector:
    def __init__(self, capabilities):
        self.declaration = capabilities
        self.calls = []

    def capabilities(self):
        return self.declaration

    def execute(self, request):
        self.calls.append(request)
        return {"version": 1, "request_id": request["request_id"], "ok": True,
                "result": {"chat": {"id": request["input"]["chat_id"]}}}


def registry(connector, evaluator=None):
    return ConnectorRegistry({("fixture-owner", "fixture-account"): [connector]},
                             read_evaluator=evaluator)


class CapabilityProjection(unittest.TestCase):
    def test_malformed_mapping_never_grants_a_connector_operation(self):
        connector = FixtureConnector({"channels.read": False})
        reg = registry(connector)
        with self.assertRaisesRegex(ConnectorError, "^unavailable$"):
            reg.execute("fixture-owner", "fixture-account", "channels.read", {"chat_id": "fixture-chat"})
        self.assertEqual(connector.calls, [])

    def check_fixture_at_registry(self, evaluator=None):
        for case in CASES:
            connector = FixtureConnector(case["input"])
            with self.subTest(case=case["name"]):
                reg = registry(connector, evaluator)
                expected = case["expected"]
                if expected["valid"]:
                    self.assertEqual(reg.advertised("fixture-owner", "fixture-account"),
                                     [(connector, set(expected["capabilities"]))])
                else:
                    with self.assertRaisesRegex(ConnectorError, "^unavailable$"):
                        reg.advertised("fixture-owner", "fixture-account")
                self.assertEqual(connector.calls, [])

    def test_reference_fixture_at_actual_registry(self):
        self.check_fixture_at_registry()

    def test_known_local_collections_and_exact_conflict_selection_are_preserved(self):
        for collection in (list, tuple, set, frozenset):
            connector = FixtureConnector(collection(["channels.read","channels.read","Reply"]))
            reg = registry(connector)
            self.assertIs(reg.select("fixture-owner", "fixture-account", "channels.read"), connector)
            with self.assertRaisesRegex(ConnectorError, "^unsupported_operation$"):
                reg.select("fixture-owner", "fixture-account", "reply")
        iterator = FixtureConnector(iter(["channels.read","channels.read"]))
        self.assertEqual(registry(iterator).advertised("fixture-owner","fixture-account"),
                         [(iterator,{"channels.read"})])
        first, other = FixtureConnector(["channels.read"]), FixtureConnector(("channels.read",))
        reg = ConnectorRegistry({("fixture-owner","fixture-account"):[first,other]})
        with self.assertRaisesRegex(ConnectorError, "^invalid_request$"):
            reg.select("fixture-owner","fixture-account","channels.read")
        self.assertEqual(first.calls + other.calls, [])

    def test_selected_core_result_and_failure_are_not_a_second_discovery_route(self):
        connector = FixtureConnector(["channels.read","channels.read"])
        for mode in ("valid","reject","exception","malformed","wrong_id","invented","dropped","wrong_type","extra"):
            seen=[]
            def evaluate(raw):
                request=json.loads(raw)
                seen.append(request)
                self.assertEqual(request["operation"],"connector.normalize_capabilities")
                self.assertEqual(request["input"],{"capabilities":["channels.read","channels.read"]})
                if mode=="exception":
                    raise RuntimeError("fixture-private")
                if mode=="malformed":
                    return b"not-json"
                projection={"valid":True,"capabilities":["channels.read"]}
                if mode=="reject":
                    projection={"valid":False}
                if mode=="invented":
                    projection["capabilities"]=["channels.read","reply"]
                if mode=="dropped":
                    projection["capabilities"]=[]
                if mode=="wrong_type":
                    projection["capabilities"]=["channels.read",1]
                if mode=="extra":
                    projection["account_ref"]="fixture-other"
                envelope={"version":1,"request_id":request["request_id"],"ok":True,"result":projection}
                if mode=="wrong_id":
                    envelope["request_id"]+="x"
                return json.dumps(envelope).encode()
            with self.subTest(mode=mode):
                reg=registry(connector,evaluate)
                if mode=="valid":
                    self.assertIs(reg.select("fixture-owner","fixture-account","channels.read"),connector)
                else:
                    with self.assertRaisesRegex(ConnectorError,"^unavailable$"):
                        reg.execute("fixture-owner","fixture-account","channels.read",{"chat_id":"fixture-chat"})
                self.assertEqual(len(seen),1)
                self.assertEqual(connector.calls,[])

    def test_dynamic_session_host_link_uses_selected_projection_without_registration(self):
        connector = FixtureConnector(["channels.read", "channels.read"])
        seen = []
        def evaluate(raw):
            request = json.loads(raw)
            seen.append(request)
            self.assertEqual(request["operation"], "connector.normalize_capabilities")
            self.assertEqual(request["input"], {"capabilities": ["channels.read", "channels.read"]})
            return json.dumps({"version": 1, "request_id": request["request_id"], "ok": True,
                "result": {"valid": True, "capabilities": ["channels.read"]}}).encode()
        reg = ConnectorRegistry({}, read_evaluator=evaluate)
        reg.linked = lambda owner, account: connector if (owner, account) == ("fixture-owner", "fixture-account") else None
        self.assertIs(reg.select("fixture-owner", "fixture-account", "channels.read"), connector)
        with self.assertRaisesRegex(ConnectorError, "^unavailable$"):
            reg.select("fixture-other", "fixture-account", "channels.read")
        self.assertEqual(len(seen), 1)
        self.assertEqual(connector.calls, [])

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE")=="1","compiled native gate not requested")
    def test_compiled_capability_projection_at_registry(self):
        import _userio_core
        self.check_fixture_at_registry(_userio_core.evaluate)


if __name__ == "__main__":
    unittest.main()
