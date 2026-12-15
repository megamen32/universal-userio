"""Local-only compatibility for explicitly installed legacy history providers."""
from .contracts import ProviderAuthenticationRequiredError


class LegacyHistoryConnector:
    legacy_history = True

    def __init__(self, store, provider, user_id, account_ref):
        self.store, self.provider, self.user_id, self.account_ref = store, provider, user_id, account_ref

    def capabilities(self):
        return ['history.refresh']

    def execute(self, request):
        target=request['input']
        conv=self.store.conversation(target['conversation_id'],user_id=self.user_id)
        if (request['account_ref'] != self.account_ref or not conv or conv['account_ref'] != self.account_ref
                or getattr(self.provider,'authorized_user',self.user_id) != self.user_id):
            raise PermissionError('account_outside_credential_scope')
        if getattr(self.provider,'authentication_required',False) is True:
            raise ProviderAuthenticationRequiredError(conv['source'])
        page=self.provider.history(peer_id=conv['peer_id'],conversation_id=conv['id'],
                                   limit=target['limit'],cursor=target['cursor'])
        for projection in page['messages']:
            self.provider.import_projection(projection,peer_id=conv['peer_id'],
                conversation_id=conv['id'],kind=conv['conversation_kind'])
        return {'version':1,'request_id':request['request_id'],'ok':True,'result':page}
