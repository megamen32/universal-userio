"""Actual stored MAX adapter and dispatcher envelope after admitted fallback.

All fixture rows are fictional. The configured connector dispatch and media
delivery are deliberately not invoked.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.adapters import MaxChannelAdapter
from universal_userio.connection_visibility import canonical_chat_ids
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.service import UserIOService
from test_rust_max_task_reply_reference import reference

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/max_message_projection.json"


def stored_projection(store,db,scope,*,augment=None,finalize=None):
    db.execute("""UPDATE messages SET sender='fixture',body='reply',received_at=123,
               provider_read=0,provider_thread_id='' WHERE user_id='fixture-owner' AND message_id='fixture-in'""")
    db.execute("""INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,provider_media_id)
               VALUES ('fixture-owner','max','fixture-in',4,'file','application/pdf','fictional.pdf',123,'fixture-media'),
               ('fixture-owner','max','fixture-in',1,'image','image/png','picture.png',0,NULL),
               ('foreign-owner','max','fixture-in',2,'file','application/pdf','foreign.pdf',100,NULL)""")
    if augment is not None:
        augment(db)
    db.commit()
    db.execute("PRAGMA query_only=ON")
    db.execute("BEGIN")
    service=SimpleNamespace(_store=store)
    service.task_reply_association_for_message=UserIOService.task_reply_association_for_message.__get__(service)
    dispatcher=SimpleNamespace(_service=service,_store=store,_optional=UserIOToolDispatcher._optional,
                               _ignored_chats=UserIOToolDispatcher._ignored_chats)
    dispatcher._attach_task_reply_association=UserIOToolDispatcher._attach_task_reply_association.__get__(dispatcher)
    dispatcher._attach_task_reply_associations=UserIOToolDispatcher._attach_task_reply_associations.__get__(dispatcher)
    channels=SimpleNamespace(adapter=lambda channel: MaxChannelAdapter(store,service,scope["user_id"]))
    tree=ast.parse((ROOT/"src/universal_userio/mcp_dispatch.py").read_text())
    branch,=[node for node in ast.walk(tree) if isinstance(node,ast.If)
             and ast.unparse(node.test)=="name == 'userio.channels.read'"]
    wrapper=ast.FunctionDef(name="route",args=ast.arguments(posonlyargs=[],args=[],kwonlyargs=[],
        kw_defaults=[],defaults=[]),body=[branch],decorator_list=[])
    context=dict(self=dispatcher,channels=channels,name="userio.channels.read",
                 arguments=dict(channel="max",message_id=scope["message_id"]),user_id=scope["user_id"],
                 canonical_chat_ids=canonical_chat_ids)
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])), "<existing MAX fallback>", "exec"),context)
    result=context["route"]()
    if finalize is not None:
        result=finalize(store,service,scope,result)
    db.commit()
    return result


def test_exact_stored_max_message_metadata_and_linked_association():
    result=reference("fixture-owner",False,True,True,stored_projection)
    assert result==json.loads(FIXTURE.read_text())
    assert [a["idx"] for a in result["message"]["attachments"]]==[1,4]
    assert "provider_media_id" not in result["message"]["attachments"][0]
    assert result["message"]["task_reply_association"]["status"]=="linked"
    assert "media_delivery" not in result and "poll" not in result["message"]


def test_same_message_base_retains_ambiguous_or_missing_receipt_status():
    ambiguous=reference("fixture-owner",True,True,True,stored_projection)
    missing=reference("fixture-owner",False,False,True,stored_projection)
    assert ambiguous["message"]["task_reply_association"]=={"status":"unresolved","reason":"multiple_exact_operation_receipts"}
    assert missing["message"]["task_reply_association"]=={"status":"unresolved","reason":"no_exact_replied_to_operation"}
    assert ambiguous["message"]["attachments"]==missing["message"]["attachments"]
