"""Internal AI and MCP read-image consumers use existing native download v1."""
import base64
import hashlib
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

from universal_userio.adapters import TelegramChannelAdapter
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import ChannelFile, InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT="telegram:123"
PEER="456"
SOURCE=f"{ACCOUNT}|{PEER}:77"
IMAGE=b"\x89PNG\r\n\x1a\nsynthetic-native"
LEGACY=ChannelFile("legacy.png","image/png",b"\x89PNG\r\n\x1a\nlegacy")

class Connector:
    def __init__(self,store):
        self.store=store;self.calls=[];self.available=True;self.bad_hash=False
    def capabilities(self):
        return ["channels.read","download"] if self.available else ["channels.read"]
    def execute(self,request):
        self.calls.append(request)
        assert request["version"]==1 and request["account_ref"]==ACCOUNT
        target=request["input"]
        if request["operation"]=="channels.read":
            assert target=={"message_id":SOURCE}
            result={"message":self.store.message(SOURCE,source="telegram")}
        else:
            assert request["operation"]=="download"
            assert target["attachment_index"]==0
            assert target["message"]["source"]["account_ref"]==ACCOUNT
            assert target["message"]["source"]["peer_id"]==PEER
            assert target["message"]["source"]["message_id"]==SOURCE
            result={"kind":"file","status":"ready","partial":False,"filename":"native.png",
                "mimeType":"image/png","dataBase64":base64.b64encode(IMAGE).decode(),
                "bytes":len(IMAGE),"sha256":"bad" if self.bad_hash else hashlib.sha256(IMAGE).hexdigest()}
        response={"version":1,"request_id":request["request_id"],"ok":True,"result":result}
        if request["operation"]=="download":response["effect"]="accepted"
        return response

class RegisteredMediaConsumers(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory();self.addCleanup(tmp.cleanup)
        self.store=SQLiteUserIOStore(Path(tmp.name)/"store.db");self.addCleanup(self.store.close)
        self.service=UserIOService(self.store,object(),object())
        self.store.register_account(account_id=ACCOUNT,provider="telegram",display_name="Fixture",
                                    can_read=True,can_reply=True,credential_ref="fixture-native")
        self.attachment={"idx":0,"kind":"photo","content_type":"image/png","size":len(IMAGE)}
        self.conversation,_=self.service.receive(InboxMessage(
            source="telegram",message_id=SOURCE,sender=PEER,body="fixture",
            received_at=100,direction="incoming",peer_id=PEER,
            conversation_kind="direct",attachments=(self.attachment,)),
            route_id="telegram",account_ref=ACCOUNT)
        self.connector=Connector(self.store)
        self.service.connector_registry=ConnectorRegistry({(self.store.default_user_id,ACCOUNT):[self.connector]})

    def image(self):
        return self.service._download_ai_image(source="telegram",message_id=SOURCE,
            attachment=self.attachment,user_id=self.store.default_user_id)

    def mcp(self,principal=None):
        return UserIOMcpSurface(self.store,self.service).dispatch("userio.channels.read",
                  {"channel":"telegram","message_id":SOURCE},principal=principal)

    def test_registered_internal_ai_uses_native_attachment(self):
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            self.assertEqual(self.image().data,IMAGE)
            old.assert_not_called()
        self.assertEqual([r["operation"] for r in self.connector.calls],["download"])

    def test_registered_mcp_image_hydration_keeps_exact_principal_and_source(self):
        principal=replace(self.store.owner(),read_only=True,messenger_accounts=(ACCOUNT,),
            messenger_grants=({"account_ref":ACCOUNT,"access":"read_only",
                "chats":[{"conversation_id":self.conversation,"access":"read_only"}]},))
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            result=self.mcp(principal)
            self.assertTrue(result["ok"])
            block=next(item for item in result["_mcp_content_blocks"] if item["type"]=="image")
            self.assertEqual(base64.b64decode(block["data"]),IMAGE)
            old.assert_not_called()
        self.assertEqual([r["operation"] for r in self.connector.calls],["channels.read","download"])

    def test_registered_failure_does_not_fall_back_to_node(self):
        self.connector.bad_hash=True
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            self.assertIsNone(self.image())
            result=self.mcp()
            self.assertTrue(result["ok"])
            self.assertFalse(result["media_delivery"][0]["image_included"])
            old.assert_not_called()

    def test_missing_download_capability_keeps_registered_owner_boundary(self):
        self.connector.available=False
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            self.assertIsNone(self.image())
            result=self.mcp()
            self.assertTrue(result["ok"])
            self.assertFalse(result["media_delivery"][0]["image_included"])
            old.assert_not_called()

    def test_mcp_download_single_authoritative_dispatch_remains(self):
        surface=UserIOMcpSurface(self.store,self.service)
        scoped=replace(self.store.owner(),read_only=True,messenger_accounts=(ACCOUNT,),
            messenger_grants=({"account_ref":ACCOUNT,"access":"read_only",
                "chats":[{"conversation_id":self.conversation,"access":"read_only"}]},))
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            for principal in (self.store.owner(),scoped):
                result=surface.dispatch("userio.channels.download",{"file_ref":"telegram:"+SOURCE},
                    principal=principal)
                self.assertTrue(result["ok"],result)
                self.assertEqual(base64.b64decode(result["file"]["data"]),IMAGE)
            old.assert_not_called()
        self.assertEqual([r["operation"] for r in self.connector.calls],["download","download"])

    def test_scoped_read_without_exact_chat_grant_never_discovers_media(self):
        principal=replace(self.store.owner(),read_only=True,messenger_accounts=(ACCOUNT,),
            messenger_grants=({"account_ref":ACCOUNT,"access":"read_only",
                "chats":[{"conversation_id":"foreign-chat","access":"read_only"}]},))
        result=self.mcp(principal)
        self.assertFalse(result["ok"])
        self.assertEqual(self.connector.calls,[])

    def test_unregistered_internal_ai_legacy_compatibility(self):
        self.service.connector_registry=ConnectorRegistry({})
        with patch.object(TelegramChannelAdapter,"download_for_ai",return_value=LEGACY) as old:
            self.assertEqual(self.image(),LEGACY)
            old.assert_called_once()
        self.assertEqual(self.connector.calls,[])

if __name__=="__main__":
    unittest.main()
