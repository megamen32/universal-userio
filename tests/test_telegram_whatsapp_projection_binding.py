"""Synthetic tests of selected pure SDK projection at existing read callsites."""
import asyncio
import json
import unittest
from datetime import datetime, timezone
from types import SimpleNamespace as N

from universal_userio.channels.telegram import TelegramAPI
from universal_userio.channels.whatsapp import WhatsAppChannel, _ref_id
from universal_userio.rust_core_binding import CoreBindingError
from userio_adapter_sdk import ChatMessage


def message(chat, message_id, text, *, sender=None, media=None, filename=None,
            caption=None, buttons=(), out=False, reply=None):
    return {"chat_id":chat,"id":message_id,"text":text,"sender_id":sender,
            "date":None,"media_type":media,"filename":filename,"caption":caption,
            "buttons":list(buttons),"out":out,"reply_to_msg_id":reply,
            "provider_message_id":None,"provider_reply_to_message_id":None}


def evaluator(handler):
    def execute(raw):
        request=json.loads(raw)
        assert set(request)=={"version","request_id","operation","input"}
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                           "result":handler(request["operation"],request["input"])}).encode()
    return execute


WA={"key":{"id":"BRIDGE-1","remoteJid":"fiction@s.whatsapp.net","fromMe":False},
    "message":{"conversation":"fixture","ignored":{"not":"sent to projection"},
               "imageMessage":{"caption":{"not":"copied"}}}}


class FakeWA:
    def __init__(self): self.drains=0
    def drain_messages(self):
        self.drains+=1
        return [WA] if self.drains==1 else []


class FakeTelegram:
    def __init__(self, replies=()):
        self.replies=list(replies);self.calls=[]
    async def get_dialogs(self):
        self.calls.append(("dialogs",))
        return [N(id=-100123,title="",entity=N(title="Fixture",username=None,megagroup=True),unread_count=2)]
    async def get_messages(self, chat, **kwargs):
        self.calls.append((chat,kwargs))
        return self.replies.pop(0)


class TelegramWhatsAppProjectionBinding(unittest.TestCase):
    def test_selected_whatsapp_projects_existing_drain_and_keeps_stable_mapping(self):
        calls=[]
        def pure(operation, inputs):
            calls.append(operation)
            self.assertEqual(operation,"whatsapp.project_message")
            self.assertEqual(inputs["bridge_id"],"BRIDGE-1")
            self.assertEqual(inputs["stable_ref_id"],_ref_id("BRIDGE-1"))
            self.assertNotIn("ignored",inputs["item"]["message"])
            self.assertEqual(inputs["item"]["message"]["imageMessage"]["caption"],{"invalid_provider_scalar":True})
            return message("fiction@s.whatsapp.net",inputs["stable_ref_id"],"fixture",sender="fiction@s.whatsapp.net")
        transport=FakeWA()
        channel=WhatsAppChannel(transport,projection_evaluator=evaluator(pure))
        result=asyncio.run(channel.read_chat("fiction@s.whatsapp.net"))
        self.assertEqual([m.text for m in result],["fixture"])
        self.assertEqual(channel._message_ids,{_ref_id("BRIDGE-1"):"BRIDGE-1"})
        self.assertEqual(calls,["whatsapp.project_message"])
        self.assertEqual(transport.drains,1)

    def test_selected_whatsapp_list_projects_summary_batch_without_second_drain(self):
        calls=[]
        ids=["second-fixture@s.whatsapp.net", "", "first-fixture@s.whatsapp.net",
             "second-fixture@s.whatsapp.net"]
        class BatchWA(FakeWA):
            def drain_messages(self):
                self.drains+=1
                return [{"key":{"id":f"fixture-{i}","remoteJid":chat,"fromMe":False},
                         "message":{"conversation":"fictional text"}}
                        for i,chat in enumerate(ids)]
        def pure(operation, inputs):
            calls.append(operation)
            if operation=="whatsapp.project_message":
                chat=inputs["item"]["key"]["remoteJid"]
                return message(chat,inputs["stable_ref_id"],"fictional text",sender=chat)
            self.assertEqual(operation,"whatsapp.project_summaries")
            self.assertEqual(inputs,{"chat_ids":ids})
            return [{"id":chat,"title":chat,"username":None,"kind":"dm","unread_count":0}
                    for chat in (ids[0],ids[2])]
        transport=BatchWA()
        selected=WhatsAppChannel(transport,projection_evaluator=evaluator(pure))
        summaries=asyncio.run(selected.list_chats())
        self.assertEqual([summary.id for summary in summaries],[ids[0],ids[2]])
        self.assertEqual(calls,["whatsapp.project_message"]*4+["whatsapp.project_summaries"])
        self.assertEqual(transport.drains,1)
        legacy=WhatsAppChannel(BatchWA())
        self.assertEqual(asyncio.run(legacy.list_chats()), summaries)

    def test_selected_whatsapp_list_rejects_wrong_batch_without_fallback(self):
        def pure(operation,inputs):
            if operation=="whatsapp.project_message":
                chat=inputs["item"]["key"]["remoteJid"]
                return message(chat,inputs["stable_ref_id"],"fixture",sender=chat)
            self.assertEqual(operation,"whatsapp.project_summaries")
            return [{"id":"unobserved-fixture","title":"unobserved-fixture","username":None,
                     "kind":"dm","unread_count":0}]
        transport=FakeWA()
        channel=WhatsAppChannel(transport,projection_evaluator=evaluator(pure))
        with self.assertRaises(CoreBindingError):
            asyncio.run(channel.list_chats())
        self.assertEqual(transport.drains,1)

    def test_whatsapp_bad_projection_is_not_retried_or_replaced_with_python(self):
        def wrong(_operation,inputs):
            return message("other",inputs["stable_ref_id"],"fixture",sender="other")
        transport=FakeWA()
        selected=WhatsAppChannel(transport,projection_evaluator=evaluator(wrong))
        with self.assertRaises(CoreBindingError):
            asyncio.run(selected.read_chat("fiction@s.whatsapp.net"))
        self.assertEqual(transport.drains,1)
        self.assertEqual(selected._inbox,[])
        legacy=WhatsAppChannel(FakeWA())
        self.assertEqual(asyncio.run(legacy.poll())[0].text,"fixture")

    def test_selected_telegram_projects_only_existing_read_results(self):
        date=datetime(2026,1,1,tzinfo=timezone.utc)
        raw=N(id=8,message="",text="fixture",sender_id=12,date=date,photo=True,
              file=N(mime_type="",name="fixture.jpg"),caption=None,buttons=[[N(text="label")]],out=False)
        prior=ChatMessage(chat_id=-100123,id=9,text="prior")
        transport=FakeTelegram([[None,raw,prior],[None,raw],raw])
        seen=[]
        def pure(operation,inputs):
            seen.append(operation)
            if operation=="telegram.project_dialog":
                return {"id":-100123,"title":"Fixture","username":None,"kind":"group","unread_count":2}
            self.assertEqual(operation,"telegram.project_message")
            self.assertNotIn("date",inputs)
            self.assertEqual(inputs["prepared_button_labels"],[["label"]])
            return message(-100123,8,"fixture",sender=12,media="image/jpeg",filename="fixture.jpg",
                           buttons=[["label"]])
        channel=TelegramAPI(transport,projection_evaluator=evaluator(pure))
        self.assertEqual(asyncio.run(channel.list_chats())[0].title,"Fixture")
        result=asyncio.run(channel.read_chat(-100123,None))
        self.assertEqual([m.text for m in result],["fixture","prior"])
        self.assertIs(result[0].date,date)
        self.assertIs(result[1],prior)
        self.assertIsNone(asyncio.run(channel.read_message(-100123,8)))
        self.assertIs(asyncio.run(channel.read_message(-100123,8)).date,date)
        self.assertEqual(transport.calls,[("dialogs",),(-100123,{}),(-100123,{"ids":8}),(-100123,{"ids":8})])
        self.assertEqual(seen,["telegram.project_dialog","telegram.project_message","telegram.project_message"])

    def test_telegram_wrong_projection_fails_without_fallback_and_legacy_still_works(self):
        raw=N(id=8,message="fixture",sender_id=12)
        transport=FakeTelegram([raw])
        selected=TelegramAPI(transport,projection_evaluator=evaluator(
            lambda _op,_inputs:message(-100123,9,"fixture",sender=12)))
        with self.assertRaises(CoreBindingError):
            asyncio.run(selected.read_chat(-100123,0))
        self.assertEqual(transport.calls,[(-100123,{"limit":0})])
        legacy=TelegramAPI(FakeTelegram([raw]))
        self.assertEqual(asyncio.run(legacy.read_chat(-100123,0))[0].id,8)


if __name__=="__main__":
    unittest.main()
