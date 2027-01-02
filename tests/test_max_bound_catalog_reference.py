"""Existing MAX logical catalog and SDK list with a fictional bound client.
Execute only relevant legacy source functions, with no wire/session/provider.
"""
import ast
import asyncio
from pathlib import Path
import sys
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch
import pytest
from universal_userio.channels.max import MaxChannel

ROOT=Path(__file__).resolve().parents[1]/"src/universal_userio"
SENTINEL=object()
CLOCK=1700000000.125

def source_functions(path,names,namespace):
    tree=ast.parse(path.read_text())
    functions=[node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef) and node.name in names]
    assert len(functions)==len(names)
    exec(compile(ast.Module(body=functions,type_ignores=[]),"reference","exec"),namespace)
    return namespace
catalog=source_functions(ROOT/"max_ingress.py",{"chat_catalog","_own_id"},
                         {"MaxClient":object,"configured_read_evaluator":lambda:None})["chat_catalog"]
chats=source_functions(ROOT/"channels/max_client.py",{"chats"},
                       {"Any":Any,"OP_GET_CHATS":SENTINEL,
                        "time":SimpleNamespace(time=lambda:CLOCK)})["chats"]

ROWS=[
    {"id":0,"title":"numeric zero skipped"},
    {"id":"0","newMessages":-1},
    {"id":"7","type":"GROUP_CHAT","newMessages":"2","participants":{"42":{},"9":{}}},
    {"id":"8","title":"fallback","type":"channel_public"},
    {"id":"7","type":"CHAT","newMessages":3,"participants":{"42":{},"9":{}}},
]
class FakeBoundClient:
    chats=chats
    profile={"profile":{"contact":{"id":"42"}}}
    def __init__(self,payload):
        self.payload=payload
        self.calls=[]
        self.contact_calls=[]
    def _roundtrip(self,operation,payload):
        assert operation is SENTINEL
        self.calls.append(payload)
        if isinstance(self.payload,Exception): raise self.payload
        return self.payload
    def contacts(self,ids):
        self.contact_calls.append(ids)
        return [{"id":9,"names":[{"name":""},{"name":"resolved"}]}]

def invoke(client):
    with patch.dict(sys.modules,{"universal_userio.max_ingress":SimpleNamespace(chat_catalog=catalog)}):
        return asyncio.run(MaxChannel(client).list_chats())

def test_legacy_catalog_fixed_count_marker_and_resolved_names_order():
    client=FakeBoundClient({"chats":ROWS})
    got=invoke(client)
    assert [(r.id,r.title,r.kind,r.unread_count,r.username) for r in got]==[
        ("0","Избранное","dm",0,None),("7","resolved","group",2,None),
        ("8","fallback","channel",0,None),("7","resolved","group",3,None)]
    assert client.calls==[{"count":50,"marker":int(CLOCK*1000)}]
    assert client.contact_calls==[[9]]

@pytest.mark.parametrize("payload",[None,{},{"chats":None},{"chats":"wrong"},[]])
def test_existing_empty_or_nonlist_catalog_shape(payload):
    client=FakeBoundClient(payload)
    assert invoke(client)==[]
    assert len(client.calls)==1
    assert client.contact_calls==[[]]

def test_existing_error_and_malformed_rows_no_retry():
    client=FakeBoundClient(RuntimeError("fixture offline"))
    with pytest.raises(RuntimeError,match="fixture offline"):invoke(client)
    assert len(client.calls)==1 and not client.contact_calls
    client=FakeBoundClient({"chats":[{"id":"first"},None]})
    with pytest.raises(AttributeError):invoke(client)
    assert len(client.calls)==1
    client=FakeBoundClient({"chats":[{"id":"first"},{"id":"other","newMessages":"invalid"}]})
    with pytest.raises(ValueError):invoke(client)
    assert len(client.calls)==1
