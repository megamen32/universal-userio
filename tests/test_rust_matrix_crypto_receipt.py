"""Actual shared Matrix answer/outbound private RPC, synthetic opaque response."""
import asyncio
import json
import sys
import types
from unittest.mock import Mock
import pytest
from universal_userio import matrix_rtc_crypto as crypto
from test_matrix_rtc_crypto import request


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_matrix_crypto_response=fn))
    if hasattr(crypto,"configured_read_evaluator"):
        monkeypatch.setattr(crypto,"configured_read_evaluator",lambda:evaluate)


def test_native_shared_rpc_receipt_drives_selected_output_and_serial_order(monkeypatch):
    seen=[]
    def decoder(line,expected):
        seen.append((json.loads(line),expected))
        return {"device_id":"native-fixture","members":[],"keys":[]}
    install_selected(monkeypatch,decoder)
    async def run():
        reader=asyncio.StreamReader()
        class Writer:
            def write(self,data):
                event=json.loads(data)
                reader.feed_data((json.dumps({"type":"matrix_crypto_result","request_id":event["request_id"],
                    "result":{"device_id":"legacy-fixture","members":[],"keys":[]}})+"\n").encode())
            async def drain(self):pass
        media=crypto.MediaEncryption(request(),reader,Writer())
        a,b=await asyncio.gather(media.rpc(),media.rpc())
        assert a==b=={"device_id":"native-fixture","members":[],"keys":[]}
        await media.close()
    asyncio.run(run())
    assert len(seen)==2 and seen[0][1]!=seen[1][1]
    assert all(value["request_id"]==expected for value,expected in seen)


def test_native_refusal_prevents_prepare_from_accepting_result(monkeypatch):
    def refusal(*args):raise RuntimeError("Matrix crypto control failed")
    install_selected(monkeypatch,refusal)
    async def run():
        reader=asyncio.StreamReader()
        class Writer:
            def write(self,data):
                event=json.loads(data)
                reader.feed_data((json.dumps({"type":"matrix_crypto_result","request_id":event["request_id"],
                    "result":{"device_id":"fixture","members":[],"keys":[]}})+"\n").encode())
            async def drain(self):pass
        incoming=request();incoming["call"].pop("caller_device")
        media=crypto.MediaEncryption(incoming,reader,Writer())
        with pytest.raises(RuntimeError,match="control failed"):await media.prepare()
        assert media.device is None and media.members==[] and media.keys==[]
        await media.close()
    asyncio.run(run())
