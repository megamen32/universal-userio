"""Synthetic local draft acknowledgement recovery; no provider writes."""
from dataclasses import replace

import pytest

from test_messenger import case
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_surface import UserIOMcpSurface


@pytest.mark.parametrize('legacy',[False,True])
def test_draft_prepare_update_delete_counter_read(case,legacy):
    store,service,provider,cid,_=case
    api=UserIOMcpSurface(store,service) if legacy else UserIOToolDispatcher(store,service)
    def invoke(name,args,principal=None):
        return api.dispatch('userio.'+name,args,principal=principal or store.owner())
    request_id='local-draft-ack-lost-1234'
    identity={'conversation_id':cid,'request_id':request_id}
    assert invoke('draft.status',identity)=={'ok':True,'draft':{'state':'absent'}}
    # The prepare acknowledgement is lost; the permanent request identity still finds it.
    draft=service.prepare_manual_message(cid,body='original',request_id=request_id,notify=False)
    read=invoke('draft.status',identity)
    assert read['draft']['id']==draft.id and read['draft']['body']=='original'
    exact={'conversation_id':cid,'draft_id':draft.id}
    assert invoke('draft.status',exact)==read
    assert invoke('draft.update',{'draft_id':draft.id,'body':'edited'})['ok']
    assert invoke('draft.status',exact)['draft']['body']=='edited'
    assert invoke('draft.status',exact,replace(store.owner(),read_only=True)) == {
        'ok':False,'error':'read_only_token'}
    # Denied reads do not disclose the draft or alter its unsent content.
    assert invoke('draft.status',exact)['draft']['body']=='edited'
    assert not invoke('draft.status',{**exact,'conversation_id':'other-conversation'})['ok']
    assert invoke('draft.delete',{'draft_id':draft.id})['ok']
    assert invoke('draft.status',exact)=={'ok':True,'draft':{'state':'absent'}}
    assert provider.calls==[]
