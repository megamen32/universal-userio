"""Exact HTTP approval branch and existing gate/service order, no effects."""
import ast
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlparse
import pytest
from universal_userio.contracts import ReplyDraft
from universal_userio.service import UserIOService, DeliveryUnavailableError
from universal_userio.http_api import meeting_recorder_http_allowed, read_only_http_allowed

ROOT=Path(__file__).resolve().parents[1]
OWNER="fictional-owner"
POST=next(node for node in ast.walk(ast.parse((ROOT/"src/universal_userio/http_api.py").read_text()))
          if isinstance(node,ast.FunctionDef) and node.name=="do_POST")


class StopBeforeEffect(Exception):
    pass


def execute(nodes, **scope):
    wrapper=ast.FunctionDef(name="route",args=ast.arguments(posonlyargs=[],args=[],kwonlyargs=[],
        kw_defaults=[],defaults=[]),body=nodes,decorator_list=[])
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])), "<existing HTTP branch>", "exec"),scope)
    return scope["route"]()


@pytest.mark.parametrize("target,expected",[
    ("/v1/drafts//a%2Fb/approve?q=1","a%2Fb"),
    ("/v1/drafts/approve","approve"),
    ("/v1/drafts//approve",""),
    ("/v1/drafts///a//approve;ignored?query=1","a"),
])
def test_actual_urlparse_and_branch_never_reads_body(target,expected):
    branch,=[node for node in ast.walk(POST) if isinstance(node,ast.If)
        and ast.unparse(node.test)=="path.startswith('/v1/drafts/') and path.endswith('/approve')"]
    calls=[]
    def approve(id,*,user_id):
        calls.append((id,user_id))
        raise StopBeforeEffect
    def forbidden(*args,**kwargs):raise AssertionError("body or response touched before service effect")
    with pytest.raises(StopBeforeEffect):
        execute([branch],path=urlparse(target).path,user_id=OWNER,
            self=SimpleNamespace(_json=forbidden,_reply=forbidden),
            service=SimpleNamespace(approve=approve))
    assert calls==[(expected,OWNER)]


@pytest.mark.parametrize("restricted,matches,principal,error,status",[
    (None,[object()],None,"inbound_scope_denied",403),
    (SimpleNamespace(meeting_recorder=True,messenger_accounts=None,read_only=False),[],None,"meeting_recording_scope_only",403),
    (SimpleNamespace(meeting_recorder=False,messenger_accounts=[],read_only=False),[],None,"messenger_scope_only",403),
    (SimpleNamespace(meeting_recorder=False,messenger_accounts=None,read_only=True),[],None,"read_only_token",403),
    (None,[],None,"unauthorized",401),
])
def test_actual_outer_gate_branches_no_credentials(restricted,matches,principal,error,status):
    target="/v1/drafts/fixture/approve"
    selected=[]
    for node in POST.body:
        if not isinstance(node,ast.If):continue
        test=ast.unparse(node.test)
        if test=="matches" or test.startswith("restricted is not None and restricted.meeting_recorder") or test.startswith("restricted is not None and restricted.messenger_accounts") or test.startswith("restricted is not None and restricted.read_only"):
            selected.append(node)
        if test=="principal is None":selected.append(node)
    replies=[]
    execute(selected,path=target,matches=matches,restricted=restricted,principal=principal,
        self=SimpleNamespace(command="POST",path=target,_reply=lambda *args:replies.append(args)),
        urlparse=urlparse,meeting_recorder_http_allowed=meeting_recorder_http_allowed,
        read_only_http_allowed=read_only_http_allowed)
    assert replies==[(status,{"error":error})]


@pytest.mark.parametrize("enabled,status,expected",[
    (False,"proposed","delivery_unavailable"),
    (True,"sending","delivery_outcome_unknown"),
    (True,"delivery_unknown","delivery_outcome_unknown"),
    (True,"proposed",None),
    (True,"approved",None),
])
def test_actual_service_no_snapshot_policy_status_and_next_gate(enabled,status,expected):
    calls=[]
    def draft(id,*,user_id):
        assert (id,user_id)==("fixture",OWNER)
        calls.append("draft")
        return ReplyDraft(id,"chat","fictional body",status)
    def claim(id,**kwargs):
        assert id=="fixture" and kwargs==dict(user_id=OWNER,expected_snapshot=None,schedule_date=None,retry_worker=None)
        calls.append("preclaim")
        raise StopBeforeEffect
    store=SimpleNamespace(_user=lambda u:u,send_enabled=lambda **kw:enabled,draft=draft,claim_draft_send=claim)
    service=SimpleNamespace(_store=store)
    if expected is not None:
        with pytest.raises(DeliveryUnavailableError) as err:
            UserIOService.approve(service,"fixture",user_id=OWNER)
        assert err.value.code==expected
        assert calls==(["draft"] if enabled else [])
    else:
        with pytest.raises(StopBeforeEffect):
            UserIOService.approve(service,"fixture",user_id=OWNER)
        assert calls==["draft","preclaim"]
