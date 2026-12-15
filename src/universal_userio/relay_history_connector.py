"""Account-bound capability over an already installed Relay provider."""


class RelayHistoryConnector:
    relay_evidence = True

    def __init__(self, store, provider, user_id, account_ref):
        self.store, self.provider, self.user_id, self.account_ref = store, provider, user_id, account_ref

    def capabilities(self):
        return ['history.refresh'] if 'history' in self.provider.operations else []

    def execute(self, request):
        target=request['input']
        chat=self.store.conversation(target['conversation_id'],user_id=self.user_id)
        if not chat or chat['account_ref']!=self.account_ref or request['account_ref']!=self.account_ref:
            return {'version':1,'request_id':request['request_id'],'ok':False,'error':{'code':'not_found'}}
        page=self.provider.history(peer_id=chat['peer_id'],conversation_id=chat['id'],
                                   limit=target['limit'],cursor=target['cursor'])
        return {'version':1,'request_id':request['request_id'],'ok':True,'result':{
            **page,'more_stored':False,'page_limit':target['limit']}}

    def prepare_projection(self, item, conv):
        return self.provider.prepare_projection(item,peer_id=conv['peer_id'],
            conversation_id=conv['id'],kind=conv['conversation_kind'])
