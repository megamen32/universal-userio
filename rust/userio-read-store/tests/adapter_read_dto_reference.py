import ast
import subprocess
import types
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def exact_source(path):
    # Read only the small tracked source at the branch's exact parent. No
    # provider transport, actual store, credentials or live metadata.
    return subprocess.check_output(
        ["git","show",f"HEAD:{path}"],cwd=ROOT,text=True
    )


class SyntheticStore:
    def accounts(self, *, user_id):
        assert user_id == "fixture-owner"
        return [{"id":"synthetic-vk","provider":"vk","enabled":True,
                 "capabilities":["read"],"credential_ref":"connector:fixture"}]

    def conversation(self, id, *, user_id):
        assert id == "synthetic-room" and user_id == "fixture-owner"
        return {"id":id,"account_ref":"synthetic-vk","source":"vk","peer_id":"fixture-peer"}


PAGE = {
    "messages":[{"text":"first"},{"text":"second"}],
    "next_cursor":"opaque-next","partial":True,"more_stored":False,"page_limit":2,
}


class SyntheticProvider:
    def __init__(self, service, account_ref, owner):
        assert service is None and account_ref=="synthetic-vk" and owner=="fixture-owner"

    def history(self, *, peer_id, conversation_id, limit, cursor):
        assert (peer_id, conversation_id, limit, cursor)==("fixture-peer","synthetic-room",2,"")
        return PAGE


def legacy_execute(request):
    source = exact_source("src/universal_userio/vk_history_connector.py")
    tree = ast.parse(source)
    connector = next(node for node in tree.body if isinstance(node,ast.ClassDef) and node.name=="VKHistoryConnector")
    execute = next(node for node in connector.body if isinstance(node,ast.FunctionDef) and node.name=="execute")
    scope={"VKMessengerProvider":SyntheticProvider}
    exec(compile(ast.Module(body=[execute],type_ignores=[]),"vk-connector-fixture","exec"),scope)
    self=types.SimpleNamespace(store=SyntheticStore(),service=None,user_id="fixture-owner",account_ref="synthetic-vk")
    return scope["execute"](self,request)


class ExistingAdapterDtos(unittest.TestCase):
    def test_exact_v1_success_envelope(self):
        request={"version":1,"request_id":"r","operation":"history.refresh",
                 "account_ref":"synthetic-vk","input":{"conversation_id":"synthetic-room","limit":2,"cursor":""}}
        self.assertEqual(legacy_execute(request),
                         {"version":1,"request_id":"r","ok":True,"result":PAGE})

    def test_invalid_request_envelope_echoes_raw_request_id(self):
        for request, request_id in [(None,None),({"request_id":7,"version":True},7),
                                     ({"request_id":"r","version":1,"operation":"wrong"},"r")]:
            self.assertEqual(legacy_execute(request),
                             {"version":1,"request_id":request_id,"ok":False,
                              "error":{"code":"invalid_request"}})

    def test_telemost_existing_http_dto_literals(self):
        source=exact_source("src/universal_userio/http_api.py")
        self.assertIn("self._reply(200,{'meetings':meetings.list(user_id)})",source)
        self.assertIn("self._reply(200,{'meeting':meetings.get(parts[4],user_id)})",source)

    def test_native_private_glue_present(self):
        self.assertTrue((ROOT/"rust/userio-read-store/src/vk_connector_v1_bridge.rs").is_file())
        self.assertTrue((ROOT/"rust/userio-core/src/telemost_metadata_http_bridge.rs").is_file())


if __name__=="__main__":
    unittest.main()
