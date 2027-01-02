"""Existing Matrix raw ordinary-event decoder reference. No provider/session."""
import ast
import math
from pathlib import Path
import pytest

root=Path(__file__).resolve().parents[1]
tree=ast.parse((root/"src/universal_userio/matrix_yandex_projection.py").read_text())
names={"_optional_text","_finite","_matrix_decoded"}
class BindingError(ValueError): pass
ns={"math":math,"CoreBindingError":BindingError}
exec(compile(ast.Module(body=[n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name in names],type_ignores=[]),"matrix-decoder","exec"),ns)
decode=ns["_matrix_decoded"]

def event(**fields):
    return {"event_id":"$fixture","sender":"fixture-sender","type":"m.room.message",
            "origin_server_ts":1000,"content":{"msgtype":"m.text","body":"text"},**fields}

def test_legacy_ordinary_raw_codec_reference_for_native_fixture():
    assert decode(event(origin_server_ts="1_000"))=={
        "event_id":"$fixture","sender":"fixture-sender","timestamp_ms":1000.0,
        "timestamp_invalid":False,"kind":"text","body":"text","original":None}
    result=decode(event(origin_server_ts="invalid",content=[1]))
    assert result["timestamp_invalid"] and result["kind"]=="invalid_message"
    with pytest.raises(BindingError):decode(event(event_id=True))

@pytest.mark.parametrize("event_data,expected",[
    (event(origin_server_ts=0),("text",0.0,False,None)),
    (event(origin_server_ts=True),("text",1.0,False,None)),
    (event(origin_server_ts="\x1c1"),("text",None,True,None)),
    (event(content={"m.relates_to":{"rel_type":"m.replace","event_id":"$original"},
                    "m.new_content":{"body":"updated"}}),("replacement",1000.0,False,"$original")),
    (event(content={"m.relates_to":{"rel_type":"m.replace"},"m.new_content":[1]}),
        ("invalid_message",1000.0,False,None)),
    (event(type="other",origin_server_ts="invalid"),("other_event",None,False,None)),
])
def test_legacy_codec_shape_and_deferred_errors(event_data,expected):
    row=decode(event_data)
    assert (row["kind"],row["timestamp_ms"],row["timestamp_invalid"],row["original"])==expected
