"""Actual SDK child serve result publication with no real SDK/model/tools."""
import asyncio
from contextlib import asynccontextmanager
import importlib
import io
import json
import os
import sys
import types
from unittest.mock import patch
import pytest
from universal_userio.voice import agentcall_fast_agent_worker as worker

HISTORY=b'{"messages":[{"role":"assistant","content":"fixture"}]}'


def setup_child(monkeypatch,tmp_path):
    files={name:tmp_path/name for name in ("config","card","context","prompt","stream","result")}
    for name,file in files.items():
        file.write_text("{}" if name in ("config","card","context") else "")
        file.chmod(0o600)
    monkeypatch.setattr(worker,"private_path",lambda value:tmp_path/os.path.basename(value))
    class Agent:
        message_history=[]
        def load_message_history(self,_):self.message_history=[]
        async def generate(self,*args):
            self.message_history=[{"role":"assistant","content":"fixture"}]
            return types.SimpleNamespace(last_text=lambda:"fixture")
    class Fast:
        def __init__(self,*args,**kwargs):pass
        def load_agents(self,*args):pass
        @asynccontextmanager
        async def run(self):yield {"voice":Agent(),"voice_status":Agent()}
    monkeypatch.setitem(sys.modules,"fast_agent.core.fastagent",types.SimpleNamespace(FastAgent=Fast))
    monkeypatch.setitem(sys.modules,"fast_agent.mcp.prompt_serialization",types.SimpleNamespace(
        load_messages=lambda _: [{"role":"user","content":"fixture"}],to_json_bytes=lambda _:HISTORY))
    monkeypatch.setitem(sys.modules,"fast_agent.types",types.SimpleNamespace(RequestParams=lambda **kwargs:None))
    monkeypatch.setitem(sys.modules,"fast_agent.core.exceptions",types.SimpleNamespace(walk_exception_chain=lambda _:[]))
    monkeypatch.setitem(sys.modules,"yaml",types.SimpleNamespace(safe_load=lambda _: {},safe_dump=lambda *a,**k:"{}"))
    boot={key:str(files[key]) for key in ("config","card","context")}
    boot.update(base_url="fixture",herder_url="fixture",mcp_python="fixture",mcp_script="fixture",model="fixture",home="fixture")
    request={key:str(files[key]) for key in ("prompt","stream","result")}
    request.update(turn="fixture-turn",agent="voice",timeout=1)
    monkeypatch.setattr(worker.sys,"stdin",io.StringIO(json.dumps(boot)+"\n"+json.dumps(request)+"\n"))
    events=[]
    class Wire:
        def write(self,line):
            event=json.loads(line)
            if event["event"]=="result":assert files["result"].read_bytes()==HISTORY
            events.append(event)
        def flush(self):pass
    async def run():
        with patch.object(asyncio.get_running_loop(),"add_signal_handler",lambda *a:None):
            await worker.serve(Wire())
    return files,events,run


def install_selected(monkeypatch,writer):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_sdk_history_write=writer))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_sdk_history")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_actual_sdk_history_native_publication_precedes_receipt(monkeypatch,tmp_path):
    files,events,run=setup_child(monkeypatch,tmp_path)
    writes=[]
    def writer(fd,payload):
        writes.append(payload)
        assert files["result"].read_bytes()==b""
        fd.write(payload);fd.flush();os.fsync(fd.fileno());return len(payload)
    install_selected(monkeypatch,writer)
    asyncio.run(run())
    assert writes==[HISTORY]
    assert [event["event"] for event in events]==["ready","result"]


def test_wrong_native_history_bytes_leave_original_reserved_empty_and_no_result(monkeypatch,tmp_path):
    files,events,run=setup_child(monkeypatch,tmp_path)
    def writer(fd,payload):
        fd.write(b"!"*len(payload));fd.flush();os.fsync(fd.fileno());return len(payload)
    install_selected(monkeypatch,writer)
    with pytest.raises(ValueError):asyncio.run(run())
    assert files["result"].read_bytes()==b""
    assert [event["event"] for event in events]==["ready"]


def test_changed_parent_reservation_never_overwritten(monkeypatch,tmp_path):
    files,events,run=setup_child(monkeypatch,tmp_path)
    replacement=tmp_path/"replacement"
    replacement.write_bytes(b"fixture newer reservation")
    replacement.chmod(0o600)
    def writer(fd,payload):
        fd.write(payload);fd.flush();os.fsync(fd.fileno())
        os.replace(replacement,files["result"])
        return len(payload)
    install_selected(monkeypatch,writer)
    with pytest.raises(ValueError,match="reservation changed"):asyncio.run(run())
    assert files["result"].read_bytes()==b"fixture newer reservation"
    assert [event["event"] for event in events]==["ready"]
