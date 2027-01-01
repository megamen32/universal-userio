"""Existing message envelope preserves a fictional adapter's aggregate field.

No claim that legacy SQLite stores this field: the supplied aggregate is
the proposed stored observation, exercised separately by the SQL fixture.
No connector calls, media retrieval, real admission or user records.
"""
import ast
from pathlib import Path
from types import SimpleNamespace
import pytest
from universal_userio.adapters import StoredChannelAdapter
from universal_userio.connection_visibility import canonical_chat_ids
from universal_userio.mcp_surface import UserIOMcpSurface

ROOT = Path(__file__).resolve().parents[1]
OWNER = "synthetic-owner"
CHANNEL = "telegram"
MESSAGE = "legacy:77"
CONVERSATION = "synthetic-room"


class FictionalTelegram(StoredChannelAdapter):
    channel = CHANNEL


def actual_envelope(aggregate, *, ignored=(), stored_record=None):
    record = dict(stored_record) if stored_record is not None else dict(source=CHANNEL,message_id=MESSAGE,conversation_id=CONVERSATION,
                  received_at=1700000077,body="fixture")
    if aggregate is not None:
        record["poll"] = aggregate
    def message(id, *, source, user_id, text_limit):
        assert (id,source,user_id,text_limit) == (MESSAGE,CHANNEL,OWNER,65_536)
        return dict(record)
    def resolve_conversation_id(cid, *, user_id):
        assert user_id == OWNER
        return CONVERSATION if cid == "synthetic-old-room" else cid
    store = SimpleNamespace(message=message, resolve_conversation_id=resolve_conversation_id)
    adapter = FictionalTelegram(store,None,OWNER)
    def select(channel):
        assert channel == CHANNEL
        return adapter
    def no_media(result, *, arguments, principal):
        assert principal.user_id == OWNER and not result["message"].get("attachments")
        return result
    surface = SimpleNamespace(_store=store,_optional=UserIOMcpSurface._optional,
                              _ignored_chats=UserIOMcpSurface._ignored_chats,
                              _include_read_media=no_media)
    arguments = dict(channel=CHANNEL,message_id=MESSAGE,ignored_chats=list(ignored),include_images=False)
    scope = dict(name="userio.channels.read",arguments=arguments,
                 self=surface,channels=SimpleNamespace(adapter=select),
                 principal=SimpleNamespace(user_id=OWNER),user_id=OWNER,
                 canonical_chat_ids=canonical_chat_ids)
    tree = ast.parse((ROOT / "src/universal_userio/mcp_surface.py").read_text())
    branch, = [node for node in ast.walk(tree) if isinstance(node,ast.If)
               and ast.unparse(node.test) == "name == 'userio.channels.read'"]
    wrapper = ast.FunctionDef(name="route",args=ast.arguments(posonlyargs=[],args=[],kwonlyargs=[],
        kw_defaults=[],defaults=[]),body=[branch],decorator_list=[])
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])), "<existing envelope>", "exec"),scope)
    return scope["route"]()


@pytest.mark.parametrize("votes", [(0,5,5),(None,None,None)])
def test_exact_nested_poll_field_keeps_order_null_and_zero(votes):
    aggregate = {"question":" Какой сезон? ","options":[
        {"text":" Весна ","votes":votes[0]},{"text":"秋","votes":votes[1]}],
        "total_voters":votes[2]}
    result = actual_envelope(aggregate)
    assert result == {"ok":True,"message":{"source":CHANNEL,"message_id":MESSAGE,
        "conversation_id":CONVERSATION,"received_at":1700000077,"body":"fixture","poll":aggregate}}
    assert set(result["message"]["poll"]) == {"question","options","total_voters"}


def test_missing_observation_not_synthesized_and_ignored_chat_refused():
    assert "poll" not in actual_envelope(None)["message"]
    with pytest.raises(KeyError,match="chat not found"):
        actual_envelope(None,ignored=(CONVERSATION,))
    with pytest.raises(KeyError,match="chat not found"):
        actual_envelope(None,ignored=("synthetic-old-room",))
