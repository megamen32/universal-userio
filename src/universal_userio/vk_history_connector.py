"""Account-bound VK history using the existing personal provider."""
from .messenger_vk import VKMessengerProvider


class VKHistoryConnector:
    def __init__(self, store, service, user_id, account_ref):
        self.store, self.service, self.user_id, self.account_ref = store, service, user_id, account_ref

    def capabilities(self):
        return ['history.refresh']

    def execute(self, request):
        rid = request.get('request_id') if isinstance(request,dict) else None
        def error(code):
            return {'version':1,'request_id':rid,'ok':False,'error':{'code':code}}
        target = request.get('input') if isinstance(request,dict) else None
        if (not isinstance(request,dict) or type(request.get('version')) is not int or request['version']!=1
                or not isinstance(rid,str) or not rid or request.get('operation')!='history.refresh'
                or request.get('account_ref')!=self.account_ref or not isinstance(target,dict)
                or set(target)!={'conversation_id','limit','cursor'} or not isinstance(target['conversation_id'],str)
                or type(target['limit']) is not int or not 1<=target['limit']<=100
                or not isinstance(target['cursor'],str) or len(target['cursor'])>1024):
            return error('invalid_request')
        account=next((a for a in self.store.accounts(user_id=self.user_id)
            if a['id']==self.account_ref and a['provider']=='vk' and a['enabled']
            and 'read' in a['capabilities'] and str(a.get('credential_ref') or '').startswith('connector:')),None)
        chat=self.store.conversation(target['conversation_id'],user_id=self.user_id)
        if not account or not chat or chat['account_ref']!=self.account_ref or chat['source']!='vk' or not chat['peer_id']:
            return error('not_found')
        page=VKMessengerProvider(self.service,self.account_ref,self.user_id).history(
            peer_id=chat['peer_id'],conversation_id=chat['id'],limit=target['limit'],cursor=target['cursor'])
        return {'version':1,'request_id':rid,'ok':True,'result':page}
