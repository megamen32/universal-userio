"""Store-selected limits at actual MCP boundaries; no live file/provider effects."""
import base64
import json
import os
import unittest
from contextlib import nullcontext
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import patch

from universal_userio.adapters import TelegramChannelAdapter
from universal_userio.contracts import ChannelFile, UserPrincipal
from universal_userio.limits import Limits
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_files import max_mcp_file_bytes
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider

OWNER = "fixture-user"
ACCOUNT = "telegram:123"
REF = "fixture-message"
CHAT = "fixture-chat"
DATA = b"abcdefgh"


class EmptyAttachmentDB:
    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def execute(self, sql, args):
        # No actual DB and no indexing mutation: no stored attachment row.
        assert sql.lstrip().startswith("SELECT a.*")
        return SimpleNamespace(fetchone=lambda:None)


class Store:
    def __init__(self, evaluator):
        self._core_read_evaluator = evaluator
        self._lock = nullcontext()
        self._connection = EmptyAttachmentDB()
        self.enabled = True

    def capability_enabled(self, *_args, **_kwargs):
        return self.enabled

    def message(self, message_id, *, source=None, user_id):
        assert message_id == REF and user_id == OWNER
        # The scoped consumer must propagate the source parsed from file_ref.
        # This fixture has a message only in Telegram; the same identifier in
        # another source is absent, just as in the actual store.
        assert source in {"telegram", "max"}, "exact source must reach the store"
        if source != "telegram":
            return None
        return {"conversation_id":CHAT}

    def conversation(self, chat_id, *, user_id):
        assert chat_id == CHAT and user_id == OWNER
        return {"id":CHAT,"account_ref":ACCOUNT,"source":"telegram"}


def principal(scoped=False, *, allowed=True):
    if not scoped:
        return UserPrincipal(OWNER,"fixture","user")
    return UserPrincipal(OWNER,"fixture","user",read_only=True,
        messenger_accounts=(ACCOUNT,),
        messenger_grants=({"account_ref":ACCOUNT,"access":"read_only",
            "chats":[{"conversation_id":CHAT if allowed else "another-chat","access":"read_only"}]},))


def fake_limits(seen, *, fail_on=None, presentations=None):
    def evaluate(raw):
        request = json.loads(raw)
        if request["operation"] == "attachment.presentation":
            assert request["input"] == {"mime":"text/plain", "suffix":".txt"}
            if presentations is not None:
                presentations.append(request["input"])
            return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,
                result={"image":False,"video":False,"text":True,"document":False})).encode()
        assert request["operation"] == "limits.resolve"
        payload = request["input"]
        assert payload["saved"] == {}
        assert set(payload["environment"]) == {"mcp_file_bytes","ocr_output_chars"}
        seen.append(payload)
        if fail_on == len(seen):
            raise RuntimeError("private fixture")
        values = {field:hex(getattr(Limits(),field)) for field in Limits.__dataclass_fields__}
        values.update(payload["environment"])
        return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,
            result={"limits":values})).encode()
    return evaluate


class FileLimitsConsumers(unittest.TestCase):
    def setUp(self):
        self.native_required = os.environ.get("USERIO_TEST_NATIVE_CORE") == "1"
        patched = patch.dict(os.environ, {"MAX_MCP_FILE_BYTES":"8",
            "USERIO_OCR_MAX_OUTPUT_CHARS":"4", "USERIO_CORE_READ_VALIDATION":"invalid-test-mode"},clear=True)
        patched.start()
        self.addCleanup(patched.stop)

    def dispatch(self, evaluator, scoped, mode, *, allowed=True, enabled=True, mutate=False,
                 source="telegram", hidden=False):
        store = Store(evaluator)
        store.enabled = enabled
        calls = []
        def download(_store, _service, who, ref, index, max_bytes):
            assert who.user_id == OWNER and ref == "telegram:"+REF
            calls.append((index,max_bytes))
            if mutate:
                os.environ["MAX_MCP_FILE_BYTES"] = "7"
            return ChannelFile("fixture.txt","text/plain",DATA)
        connection = principal(scoped, allowed=allowed)
        if hidden:
            connection = replace(connection, hidden_chats=(CHAT,))
        with patch("universal_userio.connector_download.configured_download",side_effect=download):
            result = UserIOToolDispatcher(store,SimpleNamespace()).dispatch(
                "userio.channels.download", {"file_ref":source+":"+REF,"mode":mode},
                principal=connection)
        return result,calls

    def test_owner_and_scoped_selected_base64_transport(self):
        for scoped in (False,True):
            with self.subTest(scoped=scoped):
                seen=[]
                result,calls=self.dispatch(fake_limits(seen),scoped,"base64")
                self.assertTrue(result["ok"],result)
                self.assertEqual(calls,[(0,8)])
                self.assertEqual(base64.b64decode(result["file"]["data"]),DATA)
                self.assertEqual(len(seen),1)

    def test_owner_and_scoped_selected_mcp_resource_and_legacy_parity(self):
        for scoped in (False,True):
            with self.subTest(scoped=scoped):
                seen=[]
                presentations=[]
                result,calls=self.dispatch(fake_limits(seen,presentations=presentations),scoped,"mcp_resource")
                legacy,old_calls=self.dispatch(None,scoped,"mcp_resource")
                self.assertEqual(result,legacy)
                self.assertTrue(result["ok"],result)
                self.assertEqual(calls,old_calls)
                self.assertEqual(calls,[(0,8)])
                self.assertEqual(result["file"]["text"],"abcd")
                self.assertTrue(result["file"]["text_truncated"])
                self.assertEqual(len(seen),2)  # pre-fetch and existing post-fetch cap read
                self.assertEqual(presentations,[{"mime":"text/plain","suffix":".txt"}])

    def test_post_fetch_limit_read_order_is_preserved(self):
        for scoped in (False,True):
            with self.subTest(scoped=scoped):
                os.environ["MAX_MCP_FILE_BYTES"]="8"
                seen=[]
                result,calls=self.dispatch(fake_limits(seen),scoped,"mcp_resource",mutate=True)
                self.assertFalse(result["ok"])
                self.assertIn("MAX_MCP_FILE_BYTES=7",result["error"])
                self.assertEqual(calls,[(0,8)])
                self.assertEqual([p["environment"]["mcp_file_bytes"] for p in seen],["0x8","0x7"])

    def test_scope_and_capability_denial_precede_limit_evaluator(self):
        for scoped,allowed,enabled in ((True,False,True),(True,True,False),(False,True,False)):
            with self.subTest(scoped=scoped,allowed=allowed,enabled=enabled):
                seen=[]
                result,calls=self.dispatch(fake_limits(seen),scoped,"base64",allowed=allowed,enabled=enabled)
                self.assertFalse(result["ok"])
                self.assertEqual(calls,[])
                self.assertEqual(seen,[])

    def test_cross_source_lookup_denies_before_download_or_evaluator(self):
        seen=[]
        result,calls=self.dispatch(fake_limits(seen),True,"base64",source="max")
        self.assertFalse(result["ok"],result)
        self.assertEqual(calls,[])
        self.assertEqual(seen,[])

    def test_hidden_connection_denies_before_download_or_evaluator(self):
        for scoped in (False,True):
            with self.subTest(scoped=scoped):
                seen=[]
                result,calls=self.dispatch(fake_limits(seen),scoped,"base64",hidden=True)
                self.assertEqual(result,{"ok":False,"error":"connection_read_scope_only"})
                self.assertEqual(calls,[])
                self.assertEqual(seen,[])
                control,control_calls=self.dispatch(fake_limits(seen),scoped,"base64")
                self.assertTrue(control["ok"],control)
                self.assertEqual(control_calls,[(0,8)])

    def test_selected_evaluator_failure_never_falls_back(self):
        for scoped in (False,True):
            for fail_on in (1,2):
                with self.subTest(scoped=scoped,fail_on=fail_on):
                    seen=[]
                    result,calls=self.dispatch(fake_limits(seen,fail_on=fail_on),scoped,"mcp_resource")
                    self.assertEqual(result,{"ok":False,"error":"unknown"})
                    self.assertEqual(calls,[] if fail_on==1 else [(0,8)])
                    self.assertEqual(len(seen),fail_on)

    def test_telegram_mirror_selects_owning_store_and_keeps_gate(self):
        seen=[]
        store=Store(fake_limits(seen))
        service=SimpleNamespace(_store=store)
        provider=TelegramMirrorProvider(service,ACCOUNT,OWNER,opener=lambda *_:self.fail("transport called"))
        projected={"source":{"account_ref":ACCOUNT,"conversation_id":CHAT,"message_id":REF},
                   "media":[{"attachment_index":0}]}
        with patch.object(TelegramChannelAdapter,"download",return_value=ChannelFile("fixture.txt","text/plain",DATA)) as download:
            result=provider.media(projected)
            self.assertEqual(base64.b64decode(result["dataBase64"]),DATA)
            download.assert_called_once_with(file_ref=REF,attachment_index=0,max_bytes=8)
            self.assertEqual(len(seen),1)
            with self.assertRaisesRegex(ValueError,"invalid_attachment_index"):
                provider.media(projected,attachment_index=1)
            with self.assertRaisesRegex(ValueError,"source scope conflict"):
                provider.media({**projected,"source":{**projected["source"],"account_ref":"telegram:999"}})
            download.assert_called_once()
            self.assertEqual(len(seen),1)

    def test_standalone_compatibility_and_native_gate(self):
        # No store means the existing pure Python default, regardless of the
        # startup selector. No per-request reconfiguration.
        self.assertEqual(max_mcp_file_bytes(),8)
        if self.native_required:
            import _userio_core
            for scoped in (False,True):
                result,calls=self.dispatch(_userio_core.evaluate,scoped,"mcp_resource")
                self.assertTrue(result["ok"],result)
                self.assertEqual(result["file"]["text"],"abcd")
                self.assertEqual(calls,[(0,8)])


if __name__ == "__main__":
    unittest.main()
