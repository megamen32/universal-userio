"""Dion first-page history over the existing account-bound client."""
from . import dion_chat
from .rust_core_binding import CoreBindingError, store_read_evaluator


class DionHistoryConnector:
    def __init__(self, store, service, user_id, account_ref):
        self.store, self.service, self.user_id, self.account_ref = store, service, user_id, account_ref

    def capabilities(self):
        return ['history.refresh']

    def execute(self, request):
        request_id = request.get('request_id') if isinstance(request, dict) else None
        def error(code):
            return {'version':1,'request_id':request_id,'ok':False,'error':{'code':code}}
        target = request.get('input') if isinstance(request, dict) else None
        if (not isinstance(request, dict) or type(request.get('version')) is not int or request['version'] != 1
                or not isinstance(request_id,str) or not request_id or request.get('operation') != 'history.refresh'
                or request.get('account_ref') != self.account_ref or not isinstance(target,dict)
                or set(target) != {'conversation_id','limit','cursor'} or not isinstance(target['conversation_id'],str)
                or type(target['limit']) is not int or not 1 <= target['limit'] <= 100
                or not isinstance(target['cursor'],str)):
            return error('invalid_request')
        if target['cursor']:
            return error('unsupported_operation')
        account=next((a for a in self.store.accounts(user_id=self.user_id)
            if a['id']==self.account_ref and a['provider']=='dion' and a['enabled'] and 'read' in a['capabilities']),None)
        chat=self.store.conversation(target['conversation_id'],user_id=self.user_id)
        if not account or not chat or chat['account_ref'] != self.account_ref or chat['source'] != 'dion' or not chat['peer_id']:
            return error('not_found')
        client,secret=dion_chat._client(self.service,self.user_id,self.account_ref)
        own=str(secret.get('provider_user_id') or '')
        if not own: return error('forbidden')
        page=client.history(chat['peer_id'],after='',limit=target['limit'])
        rows=page.get('messages') if isinstance(page,dict) else None
        if not isinstance(rows,list) or len(rows)>target['limit']:
            return error('unknown')
        from .messenger import Messenger
        api=Messenger(self.store,self.service,self.store.user(self.user_id))
        projected=[]
        body_evaluator=store_read_evaluator(self.store)
        for row in rows:
            if not isinstance(row,dict) or row.get('conversation_id') != chat['peer_id']:
                return error('unknown')
            try:
                message=dion_chat.dion_message(row,account_id=self.account_ref,own_user_id=own,
                    reconciled=True,body_evaluator=body_evaluator)
            except CoreBindingError:
                return error('unknown')
            if message is None: return error('unknown')
            projected.append(api._project(chat, {'message_id':message.message_id,'direction':message.direction,
                'sender':message.sender,'sender_name':message.sender_name,'body':message.body,
                'received_at':message.received_at,'edited_at':message.edited_at,'attachments':list(message.attachments),
                'provider_reply_to':message.provider_reply_to}))
        projected.sort(key=lambda x:(x['at'],x['source']['provider_message_id']))
        return {'version':1,'request_id':request_id,'ok':True,'result':{'messages':projected,
            'next_cursor':'','partial':True,'more_stored':False,'page_limit':target['limit']}}
