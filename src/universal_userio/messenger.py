"""Account-bound messenger operations shared by the HTTP and stdio MCP.

Providers own protocol/session access. This boundary owns source identity,
explicit approval, canonical projections and durable mutation outcomes.
"""
from __future__ import annotations

import base64
import hashlib
import json
import re
import time
import uuid

from .connector_contract import ConnectorError
from .contracts import DeliveryNotSubmittedError, ProviderAuthenticationRequiredError
from .channels.core import AdapterNotSupported
from .source_projection import canonical_author, canonical_source

SCHEMA = 'userio.messenger.v1'
OPERATIONS = ('read', 'history', 'has_contacted', 'download', 'reply', 'edit', 'react', 'sticker', 'file', 'file_upload', 'typing', 'button_click')
READ_OPERATIONS = frozenset({'read', 'history', 'has_contacted', 'download'})
TELEGRAM_ADMIN_OPERATIONS = frozenset({'group_create', 'group_invite', 'group_remove',
                                      'channel_create', 'channel_delete'})
TELEGRAM_CREATE_OPERATIONS = frozenset({'group_create', 'channel_create'})
DION_CREATE_OPERATIONS = frozenset({'group_create', 'channel_create'})
SAFE_ACTIONS = frozenset({'react', 'typing', 'button_click'})


def canonical(value) -> bytes:
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(',', ':'), allow_nan=False).encode('utf-8')


def digest(value) -> str:
    return hashlib.sha256(canonical(value)).hexdigest()


class Messenger:
    def __init__(self, store, service, principal):
        self.store, self.service, self.principal = store, service, principal
        self.user = principal.user_id
        self._readback_owner = uuid.uuid4().hex

    def _account(self, account_ref):
        if (self.principal.messenger_accounts is not None
                and account_ref not in self.principal.messenger_accounts):
            raise PermissionError('account_outside_credential_scope')
        account = next((a for a in self.store.accounts(user_id=self.user)
                        if a['id'] == account_ref), None)
        if account is None:
            raise KeyError('account_not_found')
        return account

    def _provider(self, account_ref):
        provider = getattr(self.service, 'messenger_providers', {}).get(account_ref)
        account=self._account(account_ref)
        registry = getattr(self.service, 'connector_registry', None)
        if registry is not None and registry.has_account(self.user, account_ref):
            from .connector_contract import MessengerConnector
            return MessengerConnector(registry, self.store, self.user, account_ref)
        if registry is not None:
            provider=registry.select_local_messenger(self.user,account_ref,account,provider)
        if provider is not None and getattr(provider,'authorized_user',self.user)!=self.user:
            return None
        return provider

    def _first_contact(self, account_ref, account):
        """Whether a first contact with a contact outside the history is possible.

        Resolving a new peer is a separate capability from answering an
        existing chat: it needs the provider's own live session, which can
        be unavailable while the account itself is healthy. The declared
        answer must match what the call can actually do.
        """
        starter = getattr(self.service, 'contact_starter', None)
        support = ({'supported': False, 'availability': 'unavailable',
                    'reason': 'provider_not_supported'} if starter is None else
                   starter.resolution_support(user_id=self.user, account_ref=account_ref))
        operations = {}
        for name in ('resolve', 'prepare'):
            reason = ''
            if not support['supported']:
                reason = support['reason']
            elif not account['enabled']:
                reason = 'account_disabled'
            elif self.principal.read_only:
                reason = 'read_only_token'
            elif name == 'prepare' and 'reply' not in account['capabilities']:
                reason = 'account_capability_disabled'
            elif not self.store.capability_enabled(
                    'send' if name == 'prepare' else 'read', user_id=self.user):
                reason = 'user_capability_disabled'
            elif self.principal.messenger_grants is not None:
                grant = next((g for g in self.principal.messenger_grants
                              if g['account_ref'] == account_ref), None)
                if grant is None:
                    reason = 'account_outside_credential_scope'
                elif name == 'prepare' and (grant.get('access') != 'read_write'
                                          or grant.get('chats') is not None):
                    reason = 'account_scope_required_for_new_contact'
            operations[name] = {
                'supported': bool(support['supported']), 'allowed': not reason,
                'reason': reason, 'availability': support['availability'],
            }
        allowed = all(item['allowed'] for item in operations.values())
        reason = next((item['reason'] for item in operations.values() if item['reason']), '')
        return {
            'supported': bool(support['supported']), 'allowed': allowed, 'reason': reason,
            'availability': support['availability'], 'operations': operations,
        }

    def _dion_creation_capability(self, account_ref, account=None, provider=None):
        account = account or self._account(account_ref)
        provider = provider or self._provider(account_ref)
        supported = account['provider'] == 'dion' and callable(getattr(provider,'execute_creation',None))
        reason = ''
        if not supported: reason = 'provider_not_supported'
        elif not account['enabled']: reason = 'account_disabled'
        elif self.principal.read_only: reason = 'read_only_token'
        elif 'reply' not in account['capabilities']: reason = 'account_capability_disabled'
        elif not self.store.capability_enabled('send', user_id=self.user): reason = 'user_capability_disabled'
        elif self.principal.messenger_grants is not None:
            grant = next((g for g in self.principal.messenger_grants if g['account_ref'] == account_ref),None)
            if not grant or not grant.get('dion_admin',False) or grant['access'] != 'read_write':
                reason = 'dion_admin_permission_required'
            elif grant['chats'] is not None: reason = 'dion_admin_create_requires_account_scope'
        elif self.principal.messenger_accounts is not None: reason = 'dion_admin_permission_required'
        return {'supported':supported,'allowed':supported and not reason,'reason':reason,
                'actions':sorted(DION_CREATE_OPERATIONS),
                'direct_actions':[],'approval_required_actions':sorted(DION_CREATE_OPERATIONS)}

    def capabilities(self, account_ref):
        account = self._account(account_ref)
        provider = self._provider(account_ref)
        try:
            ops = getattr(provider, 'operations', ()) if provider is not None else ()
        except ConnectorError:
            ops = ()
        registry = getattr(self.service, 'connector_registry', None)
        authentication_required = getattr(provider, 'authentication_required', False) is True
        result = {}
        for name in OPERATIONS:
            # All registered accounts have bounded stored reading; live
            # history/media and mutations require an actual configured route.
            supported = name in {'read', 'history', 'has_contacted'} or name in ops
            reason = ''
            if not supported: reason = 'provider_not_supported'
            elif not account['enabled']: reason = 'account_disabled'
            elif name not in READ_OPERATIONS and self.principal.read_only: reason = 'read_only_token'
            elif ('read' if name in READ_OPERATIONS else 'reply') not in account['capabilities']:
                reason = 'account_capability_disabled'
            elif not self.store.capability_enabled(
                    'download' if name == 'download' else 'read' if name in READ_OPERATIONS else 'send', user_id=self.user):
                reason = 'user_capability_disabled'
            elif authentication_required and name not in {'read', 'history'}:
                reason = 'provider_authentication_required'
            result[name] = {'supported': supported, 'allowed': supported and not reason, 'reason':reason}
            if name in SAFE_ACTIONS:
                result[name]['approval_required'] = False
            if name=='react':
                result[name]['removal_supported'] = supported and self._reaction_removal_supported(account_ref, provider)
            if name=='typing' and supported:
                result[name]['stop_mode']=getattr(provider,'typing_stop_mode','provider_command')
        registered = registry is not None and registry.has_account(self.user,account_ref)
        live_history = 'history.refresh' in ops if registered else 'history' in ops
        if not registered and not live_history and registry is not None:
            live_history = registry.select_local_history(self.store, self.user, account_ref) is not None
        if registered:
            for operation in ('schedule','scheduled_list','scheduled_edit','scheduled_cancel','media_send'):
                if operation in ops:
                    allowed = (account['enabled'] and not self.principal.read_only and 'reply' in account['capabilities']
                               and self.store.send_enabled(user_id=self.user) and self.store.capability_enabled('send',user_id=self.user)
                               and (operation not in ('scheduled_list','scheduled_edit','scheduled_cancel')
                                    or self.store.capability_enabled('read',user_id=self.user) and 'read' in account['capabilities']))
                    result[operation] = {'supported':True,'allowed':allowed,'reason':'' if allowed else 'capability_disabled'}
        # REMOVE_AFTER 2027-03-21: replace QR-only admin capability/preflight/execute routing
        # with registered group/channel operations; retain all grants, confirmations and readback.
        admin_outbox=getattr(self.service,'telegram_outbox',None)
        rust_admin = registered and 'group_create' in ops
        legacy_ready = getattr(admin_outbox, 'contact_resolution_status', None)
        legacy_admin = (not registered and str(account.get('credential_ref') or '').startswith('telegram-qr:')
            and callable(getattr(provider,'execute_telegram_admin',None))
            and callable(getattr(admin_outbox,'telegram_admin_prepare',None))
            and callable(getattr(admin_outbox,'telegram_admin_execute',None))
            and (not callable(legacy_ready) or (legacy_ready(account_ref) or {}).get('resolvable') is not False))
        admin_actions = (TELEGRAM_ADMIN_OPERATIONS if legacy_admin else
                         frozenset({'group_create'}) if rust_admin else frozenset())
        admin_supported = account['provider']=='telegram' and account['enabled'] and bool(admin_actions)
        if not admin_supported:
            admin_actions = frozenset()
        admin_reason=''
        if not admin_supported: admin_reason='provider_not_supported'
        elif self.principal.messenger_grants is not None:
            grant=next((g for g in self.principal.messenger_grants if g['account_ref']==account_ref),None)
            if grant is None: admin_reason='account_outside_credential_scope'
            elif not grant.get('telegram_admin',False): admin_reason='telegram_admin_permission_required'
        elif self.principal.messenger_accounts is not None:
            admin_reason='telegram_admin_permission_required'
        elif self.principal.read_only: admin_reason='read_only_token'
        elif 'reply' not in account['capabilities']: admin_reason='account_capability_disabled'
        elif not self.store.capability_enabled('send',user_id=self.user): admin_reason='user_capability_disabled'
        provider_upload_limit=self._upload_limit(provider)
        storage_upload_limit=self._storage_upload_limit()
        effective_upload_limit=(min(provider_upload_limit,storage_upload_limit)
            if type(provider_upload_limit) is int else None)
        web_upload_mode = None
        if registered or (registry and account['provider'] in registry.http_file_send_policies):
            web_upload_mode = 'messenger' if result['file']['allowed'] and result['file_upload']['allowed'] else 'disabled'
            if (account['provider'] in registry.draft_upload_factories and result['reply']['allowed']
                    and not {'file', 'file_upload'}.intersection(ops)):
                web_upload_mode = None
        return {'schema':SCHEMA, 'account_ref':account_ref, 'channel':account['provider'],
                'web_upload_mode':web_upload_mode,
                'sender_id':getattr(provider, 'sender_id', ''),
                'history_mode':'provider' if live_history and not authentication_required else 'stored',
                'provider_status':'authentication_required' if authentication_required else 'configured' if provider is not None else 'unconfigured',
                'credential_scope':('scoped_messenger' if self.principal.messenger_grants is not None
                                    else 'messenger_actions' if self.principal.messenger_accounts is not None
                                    else 'read_only' if self.principal.read_only else 'full_access'),
                'operations':result,
                'dion_admin':self._dion_creation_capability(account_ref, account, provider),
                'first_contact':self._first_contact(account_ref, account),
                'telegram_admin':{'supported':admin_supported,'allowed':admin_supported and not admin_reason,
                    'reason':admin_reason,'actions':sorted(admin_actions),
                    'direct_actions':sorted(admin_actions & TELEGRAM_CREATE_OPERATIONS),
                    'approval_required_actions':sorted(admin_actions - TELEGRAM_CREATE_OPERATIONS)},
                **({'reaction_options':provider.reaction_options} if hasattr(provider,'reaction_options') else {}),
                'upload_limits':{'max_bytes':effective_upload_limit,
                    'provider_max_bytes':provider_upload_limit,
                    'storage_max_bytes':storage_upload_limit,'ttl_seconds':900}}

    def _storage_upload_limit(self):
        from .messenger_uploads import MAX_STORAGE_BYTES
        import sqlite3
        getlimit=getattr(self.store._connection,'getlimit',None)
        sqlite_limit=getlimit(getattr(sqlite3,'SQLITE_LIMIT_LENGTH',0)) if callable(getlimit) else MAX_STORAGE_BYTES
        return min(MAX_STORAGE_BYTES,sqlite_limit)

    @staticmethod
    def _upload_limit(provider):
        from .messenger_uploads import MAX_BYTES
        get_limit=getattr(provider,'upload_limit',None)
        if callable(get_limit):
            try:
                value=get_limit()
                if type(value) is int and value>0:return min(value,MAX_BYTES)
            except Exception:
                pass
        return MAX_BYTES

    def _allow(self, account_ref, operation):
        registry = getattr(self.service, 'connector_registry', None)
        if operation in {'read', 'history', 'has_contacted'} and registry is not None and registry.has_account(self.user, account_ref):
            account = self._account(account_ref)
            if not account['enabled'] or 'read' not in account['capabilities'] or not self.store.capability_enabled('read', user_id=self.user):
                raise PermissionError('account_or_user_read_disabled')
            return
        capability = self.capabilities(account_ref)['operations'][operation]
        if not capability['allowed']:
            if capability['reason'] == 'provider_authentication_required':
                raise ProviderAuthenticationRequiredError(self._account(account_ref)['provider'])
            raise PermissionError(capability['reason'])

    def _conversation(self, account_ref, conversation_id):
        conv = self.store.conversation(conversation_id, user_id=self.user)
        # REMOVE_AFTER 2027-03-14: replace Gmail-specific conversation routing with an
        # account-owned projection capability; do not remove the account/source checks.
        if conv and self._account(account_ref)['provider']=='gmail':
            provider=self._provider(account_ref)
            if callable(getattr(provider,'conversation',None)):
                return provider.conversation(conv)
        if not conv or conv['account_ref'] != account_ref:
            raise KeyError('conversation_not_found')
        if conv['source'] != self._account(account_ref)['provider']:
            raise ValueError('account_source_conflict')
        return conv

    def _message(self, conv, message_id):
        msg = self.store.message(message_id, source=conv['source'], user_id=self.user)
        if not msg or msg['conversation_id'] != conv['id']:
            raise KeyError('message_not_found')
        return msg

    def _project(self, conv, msg):
        account_ref, peer, mid = conv['account_ref'], str(conv['peer_id']), str(msg['message_id'])
        provider_id = ''
        if conv['source'] in {'telegram','vk','max'} and mid.startswith(account_ref+'|'+peer+':'):
            provider_id = mid[len(account_ref+'|'+peer+':'):]
        elif conv['source'] == 'telegram' and mid.startswith(peer+':'):
            # Ingestion preserves legacy keys when hydrating this exact scoped
            # conversation. Keep that stored identity while recovering its ID.
            provider_id = mid[len(peer+':'):]
        elif conv['source'] == 'max' and mid.startswith('max-'+peer+'-'):
            provider_id = mid[len('max-'+peer+'-'):]
        if conv['source']=='dion':
            prefix=account_ref+'|'+peer+':'
            if not mid.startswith(prefix) or not re.fullmatch(r'[A-Za-z0-9_-]{1,160}',mid[len(prefix):]):
                raise ValueError('provider_source_id_unavailable')
            provider_id=mid[len(prefix):]
        elif conv['source'] not in {'telegram','max','vk'}: provider_id=mid
        if not provider_id or conv['source'] in {'telegram','max','vk'} and not re.fullmatch(r'[1-9][0-9]*', provider_id):
            raise ValueError('provider_source_id_unavailable')
        routing = {}
        media = []
        attachments = msg.get('attachments') or self.store.attachments_for_message(
            source=conv['source'], message_id=mid, user_id=self.user)
        for idx, a in enumerate(attachments):
            if a.get('kind') == 'telegram_routing':
                try: routing = json.loads(str(a.get('provider_ref') or '{}'))
                except (TypeError, ValueError): routing = {}
                if not isinstance(routing, dict): routing = {}
                continue
            media.append({k:a[k] for k in ('kind','filename','content_type','size','idx') if k in a} |
                         {'message_id':mid, 'attachment_index':idx,
                          'attachment_id':str(a.get('attachment_id') or '')})
        outgoing = msg['direction'] == 'outgoing'
        channel = self._account(account_ref)['provider']
        # One canonical rule for who wrote a message: the stored sender is the
        # chat counterpart, never the author of an outgoing message.
        author = canonical_author(
            channel=channel, account_ref=account_ref,
            conversation_kind=str(conv['conversation_kind']), peer_id=peer,
            direction=str(msg['direction']), sender=str(msg['sender']),
            sender_name=str(msg.get('sender_name') or ''), routing=routing,
            gmail_sender_id=(self._provider(account_ref).sender_id
                             if outgoing and channel == 'gmail' else ''),
        )
        source = canonical_source(
            account_ref=account_ref, conversation_id=conv['id'], peer_id=peer,
            conversation_kind=str(conv['conversation_kind']), channel=channel,
            message_id=mid, provider_message_id=provider_id,
            direction=str(msg['direction']), routing=routing,
            thread_id=str(msg.get('provider_thread_id') or ''),
            reply_to=str(msg.get('provider_reply_to') or ''))
        # Provider-ingested sender classification, never inferred from names,
        # usernames, forwarded-message authors or other group participants.
        # Omit unknown metadata rather than claiming an unclassified bot is human.
        if (not outgoing and channel == 'telegram'
                and str(routing.get('author_id') or '') == author['id']
                and type(routing.get('author_is_bot')) is bool):
            author['is_bot'] = routing['author_is_bot']
        return {'source':source, 'author':author, 'text':str(msg['body']),
                'at':msg['received_at'], 'edited_at':msg.get('edited_at', 0), 'media':media}

    def resolve(self, account_ref, peer_id, provider_message_id):
        self._allow(account_ref,'read')
        channel=self._account(account_ref)['provider']
        if channel=='gmail':
            provider=self._provider(account_ref)
            if not callable(getattr(provider,'resolve',None)):raise ValueError('provider_resolve_unavailable')
            cid=provider.resolve(peer_id,provider_message_id)
            conv=self._conversation(account_ref,cid)
            return {'account_ref':account_ref,'conversation_id':cid,
                'message':self._project(conv,self._message(conv,provider_message_id)),
                'fresh':False,'mode':'stored','provider_read_acknowledged':False}
        if not isinstance(peer_id,str) or not (re.fullmatch(r'-?[1-9][0-9]*',peer_id)
                                              or peer_id=='0' and channel=='max'):
            raise ValueError('exact_peer_required')
        if not isinstance(provider_message_id,str) or not re.fullmatch(r'[1-9][0-9]*',provider_message_id):
            raise ValueError('exact_provider_message_id_required')
        registry=getattr(self.service,'connector_registry',None)
        if (channel=='telegram' and registry is not None and registry.has_account(self.user,account_ref)
                and sum('history_page' in caps for _,caps in registry.advertised(self.user,account_ref))==1):
            from .connector_source import resolve_source
            return resolve_source(self,registry,account_ref,peer_id,provider_message_id)
        provider=self._provider(account_ref)
        if getattr(provider, 'authentication_required', False) is True:
            raise ProviderAuthenticationRequiredError(channel)
        if not callable(getattr(provider,'message',None)) or not callable(getattr(provider,'import_projection',None)):
            raise ValueError('provider_resolve_unavailable')
        channel=self._account(account_ref)['provider']
        key=f'{channel}:{account_ref}:{peer_id}'
        conversation_id=self.store.conversation_id_for_key(key,user_id=self.user)
        conversation_id=conversation_id or 'conv_'+hashlib.sha256((self.user+'\0'+key).encode()).hexdigest()[:24]
        p=provider.message(peer_id=peer_id,provider_message_id=provider_message_id,conversation_id=conversation_id)
        if p['source']['provider_message_id']!=provider_message_id: raise ValueError('provider_source_mismatch')
        kind=p['source'].get('conversation_kind') or 'unknown'
        provider.import_projection(p,peer_id=peer_id,conversation_id=conversation_id,kind=kind)
        conv=self._conversation(account_ref,conversation_id)
        projected=self._project(conv,self._message(conv,p['source']['message_id']))
        if isinstance(p.get('reaction_info'),dict): projected['reaction_info']=p['reaction_info']
        if isinstance(p.get('reaction_readback'),dict): projected['reaction_readback']=p['reaction_readback']
        return {'account_ref':account_ref,'conversation_id':conversation_id,
                'message':projected,
                'fresh':True,'provider_read_acknowledged':False}

    def history(self, account_ref, conversation_id, *, limit=50, cursor='', refresh=False):
        account = self._account(account_ref)
        if not account['enabled'] or 'read' not in account['capabilities'] or not self.store.capability_enabled('read', user_id=self.user):
            raise PermissionError('history_not_allowed')
        conv = self._conversation(account_ref, conversation_id)
        if type(limit) is not int or not 1 <= limit <= 100:
            raise ValueError('limit_must_be_1_to_100')
        if type(refresh) is not bool: raise ValueError('refresh_must_be_boolean')
        if not isinstance(cursor, str) or len(cursor) > 1024: raise ValueError('invalid_cursor')
        if refresh:
            self._allow(account_ref, 'history')
            registry = getattr(self.service, 'connector_registry', None)
            if registry is not None and registry.has_account(self.user, account_ref):
                from .connector_live_history import refresh_history
                return refresh_history(self, registry, account_ref, conv, limit, cursor)
            local = registry.select_local_history(self.store, self.user, account_ref) if registry else None
            if local is not None:
                from .connector_live_history import refresh_history
                return refresh_history(self, registry, account_ref, conv, limit, cursor, connector=local)
            provider=self._provider(account_ref)
            if getattr(provider, 'authentication_required', False) is True:
                raise ProviderAuthenticationRequiredError(conv['source'])
            binding=registry.select_legacy_history(self.store,self.user,account_ref,provider) if registry else None
            if binding is None: raise ValueError('provider_history_unavailable')
            page=registry.execute(self.user,account_ref,'history.refresh',
                {'conversation_id':conv['id'],'limit':limit,'cursor':cursor},connector=binding)
            return {'schema':SCHEMA,'account_ref':account_ref,'conversation_id':conv['id'],
                    **page,'fresh':True,'mode':'provider','provider_read_acknowledged':False}
        registry = getattr(self.service, 'connector_registry', None)
        if registry is not None and registry.has_account(self.user, account_ref):
            result = registry.history(self.user, account_ref, {'conversation_id': conv['id'],
                                                                'limit': limit, 'cursor': cursor})
            if result is not None:
                return result
        return self._stored_history(account_ref, conv, limit=limit, cursor=cursor)

    def _stored_history(self, account_ref, conv, *, limit, cursor):
        values = [self.user, conv['id']]
        where = ''
        if cursor:
            if not isinstance(cursor,str) or len(cursor)>1024: raise ValueError('invalid_cursor')
            try:
                c = json.loads(base64.urlsafe_b64decode(cursor.encode()))
                if (c['account_ref'],c['conversation_id']) != (account_ref,conv['id']):
                    raise ValueError('cursor_scope_conflict')
                if type(c['rowid']) is not int or type(c['at']) not in (int,float):
                    raise ValueError('invalid_cursor')
            except (KeyError, TypeError, ValueError): raise ValueError('invalid_cursor') from None
            where = ' AND (received_at<? OR (received_at=? AND rowid<?))'
            values.extend([c['at'],c['at'],c['rowid']])
        with self.store._lock:
            rows = self.store._connection.execute(
                'SELECT rowid AS _rowid,* FROM messages WHERE user_id=? AND conversation_id=? '
                'AND deleted_at IS NULL'+where+' ORDER BY received_at DESC,rowid DESC LIMIT ?',
                [*values,limit+1]).fetchall()
        page = rows[:limit]
        next_cursor = ''
        if len(rows)>limit:
            last = page[-1]
            next_cursor = base64.urlsafe_b64encode(canonical({'account_ref':account_ref,
                'conversation_id':conv['id'], 'at':last['received_at'], 'rowid':last['_rowid']})).decode()
        return {'schema':SCHEMA,'account_ref':account_ref,'conversation_id':conv['id'],
                'messages':[self._project(conv,dict(row)) for row in reversed(page)],
                'next_cursor':next_cursor,'partial':True,'fresh':False,'mode':'stored',
                'more_stored':bool(next_cursor)}

    def events(self, account_ref, *, after=None, limit=50):
        """Account transport feed, without changing personal AI policy or read state.

        A new consumer starts at the current head. History/recovery rows never
        dispatch, and account filtering happens before pagination.
        """
        self._allow(account_ref, 'read')
        if after is not None and (type(after) is not int or not 0 <= after < 2**63):
            raise ValueError('invalid_event_cursor')
        if type(limit) is not int or not 1 <= limit <= 100:
            raise ValueError('limit_must_be_1_to_100')
        provider=self._provider(account_ref)
        # REMOVE_AFTER 2027-03-14: replace legacy mail-source event feed with the same
        # registered account projection; migrate aliases and prove account isolation first.
        mail_source=getattr(provider,'source','') if self._account(account_ref)['provider']=='gmail' else ''
        account_filter='c.source=?' if mail_source else 'c.account_ref=?'
        feed_ref=mail_source or account_ref
        with self.store._lock:
            head = self.store._connection.execute('''SELECT COALESCE(MAX(e.seq),0)
                FROM workspace_events e JOIN conversations c
                ON c.user_id=e.user_id AND c.id=e.conversation_id
                WHERE e.user_id=? AND '''+account_filter, (self.user, feed_ref)).fetchone()[0]
            if after is None:
                rows = []
            else:
                rows = self.store._connection.execute('''SELECT e.seq,e.eligible,e.message_id,e.conversation_id
                    FROM workspace_events e JOIN conversations c
                    ON c.user_id=e.user_id AND c.id=e.conversation_id
                    JOIN messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
                    WHERE e.user_id=? AND '''+account_filter+''' AND e.seq>? AND e.seq<=?
                    AND e.reconciled=0 AND m.direction='incoming' AND m.deleted_at IS NULL
                    ORDER BY e.seq LIMIT ?''', (self.user, feed_ref, after, head, limit+1)).fetchall()
            more = len(rows) > limit
            events = []
            for row in rows[:limit]:
                conv = self._conversation(account_ref, row['conversation_id'])
                events.append({'seq':row['seq'], 'analysis_eligible':bool(row['eligible']),
                    'message':self._project(conv, self._message(conv, row['message_id']))})
        return {'schema':SCHEMA, 'account_ref':account_ref, 'events':events,
                'head':head, 'next_cursor':events[-1]['seq'] if more else max(head, after or 0),
                'has_more':more, 'initialized':after is None, 'provider_read_acknowledged':False}

    # REMOVE_AFTER 2027-03-07: retire action journal DDL and direct transaction ownership in Messenger;
    # the shared versioned mutation repository must own intent, CAS, receipt and readback leases.
    # Keep approval/source checks at the command boundary and provider effects outside SQL transactions.
    def _init_actions(self):
        # Operation journal, not a second policy/credential system. The same
        # authenticated UserIO principal and account permissions govern it.
        with self.store._lock, self.store._connection:
            self.store._connection.execute('''CREATE TABLE IF NOT EXISTS messenger_actions (
                user_id TEXT NOT NULL,id TEXT NOT NULL,request_id TEXT NOT NULL,
                envelope TEXT NOT NULL,hash TEXT NOT NULL,status TEXT NOT NULL,
                created_at REAL NOT NULL,receipt TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(user_id,id),UNIQUE(user_id,request_id))''')
            # A separate journal preserves provider ACK evidence without
            # exposing it as the final receipt before authoritative readback.
            self.store._connection.execute('''CREATE TABLE IF NOT EXISTS messenger_mutation_readback (
                user_id TEXT NOT NULL, action_id TEXT NOT NULL,
                state TEXT NOT NULL, candidate TEXT NOT NULL DEFAULT '',
                retry_claimed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(user_id,action_id))''')
            from .mutation_readback_schedule import initialize
            initialize(self.store._connection)

    @staticmethod
    def _payload(action, payload):
        if not isinstance(payload,dict): raise ValueError('payload_must_be_object')
        keys = {'reply':{'text','format'},'edit':{'text','expected_text','format'},'react':{'emoji'},
                'sticker':{'media_message_id','attachment_index'},'file':{'media_message_id','attachment_index','caption'},
                'typing':{'active'},'button_click':{'row','column','button_text','callback_data_base64'}}
        if action=='file' and 'upload_id' in payload:
            if set(payload)-{'upload_id','caption','force_document'} or not isinstance(payload['upload_id'],str) or not re.fullmatch(r'upload_[0-9a-f]{64}',payload['upload_id']):
                raise ValueError('invalid_upload_payload')
            if 'caption' in payload and (not isinstance(payload['caption'],str) or len(payload['caption'])>4096):
                raise ValueError('invalid_caption')
            if 'force_document' in payload and type(payload['force_document']) is not bool:
                raise ValueError('invalid_force_document')
            return dict(payload)
        if action not in keys or set(payload)-keys[action]: raise ValueError('invalid_action_payload')
        if action in {'reply','edit'}:
            if not isinstance(payload.get('text'),str) or not payload['text'].strip() or len(payload['text'])>65536:
                raise ValueError('text_required')
            if 'format' in payload and payload['format'] != 'telegram_markdown':
                raise ValueError('invalid_text_format')
        if action=='edit' and not isinstance(payload.get('expected_text'),str): raise ValueError('expected_text_required')
        if action=='react' and (not isinstance(payload.get('emoji'),str) or len(payload['emoji'])>16
                               or payload['emoji'] and not payload['emoji'].strip()):
            raise ValueError('emoji_required')
        if action in {'file','sticker'}:
            if not isinstance(payload.get('media_message_id'),str) or type(payload.get('attachment_index')) is not int:
                raise ValueError('owned_media_reference_required')
            if not 0<=payload['attachment_index']<=7: raise ValueError('invalid_attachment_index')
            if action=='file' and ('caption' in payload and (not isinstance(payload['caption'],str) or len(payload['caption'])>4096)):
                raise ValueError('invalid_caption')
        if action=='typing' and type(payload.get('active')) is not bool: raise ValueError('active_boolean_required')
        if action=='button_click':
            import base64
            if (type(payload.get('row')) is not int or not 0<=payload['row']<=99
                    or type(payload.get('column')) is not int or not 0<=payload['column']<=99
                    or not isinstance(payload.get('button_text'),str) or not payload['button_text'].strip()
                    or len(payload['button_text'])>256
                    or not isinstance(payload.get('callback_data_base64'),str)):
                raise ValueError('invalid_button_click')
            try: data=base64.b64decode(payload['callback_data_base64'],validate=True)
            except (ValueError,base64.binascii.Error): raise ValueError('invalid_callback_data') from None
            if not data or len(data)>64 or base64.b64encode(data).decode('ascii')!=payload['callback_data_base64']:
                raise ValueError('invalid_callback_data')
        return dict(payload)

    def _binding(self, conv, message_id):
        projected = self._project(conv,self._message(conv,message_id))
        source, author = projected['source'], projected['author']
        binding = {key:source[key] for key in ('account_ref','peer_id','provider_message_id',
                  'direction','thread_id','reply_to_provider_message_id')}
        binding.update(author_id=author['id'], edited_at=int(projected['edited_at'] or 0),
                       text_sha256=hashlib.sha256(projected['text'].encode('utf-8')).hexdigest())
        projected['binding'] = binding
        return projected, digest(binding)

    def media(self, account_ref, conversation_id, message_id, attachment_index=0):
        return self._media(account_ref, conversation_id, message_id, attachment_index, 7)

    def _media(self, account_ref, conversation_id, message_id, attachment_index, max_index):
        if type(attachment_index) is not int or not 0<=attachment_index<=max_index: raise ValueError('invalid_attachment_index')
        self._allow(account_ref,'download')
        conv=self._conversation(account_ref,conversation_id)
        msg=self._message(conv,message_id)
        projected=self._project(conv,msg)
        provider=self._provider(account_ref)
        reader=getattr(provider,'media',None)
        if not callable(reader): raise ValueError('provider_media_unavailable')
        return {'schema':SCHEMA,'account_ref':account_ref,'conversation_id':conv['id'],
                'source':projected['source'],'content':reader(projected,attachment_index=attachment_index),
                'provider_read_acknowledged':False}

    def _source_still_current(self, conv, envelope):
        _, source_hash = self._binding(conv,envelope['source_message_id'])
        if source_hash!=envelope['source_hash']: raise ValueError('source_snapshot_conflict')
        if envelope['media_hash']:
            media, _ = self._binding(conv,envelope['payload']['media_message_id'])
            if self._media_hash(media,envelope['payload']['attachment_index'])!=envelope['media_hash']:
                raise ValueError('media_snapshot_conflict')
        if 'upload_id' in envelope['payload']:
            self._allow(envelope['account_ref'],'file_upload')
            from .messenger_uploads import MessengerUploads
            MessengerUploads(self.store,self.user).data(envelope)

    def upload(self, account_ref, conversation_id, source_message_id, *, filename, mime_type, data_base64, sha256, request_id):
        self._allow(account_ref,'file_upload')
        self._allow(account_ref,'file')
        conv=self._conversation(account_ref,conversation_id)
        if not self.store.route_allowed(user_id=self.user,source=conv['source'],route_id=conv['route_id']):
            raise PermissionError('route_disabled')
        projected,source_hash=self._binding(conv,source_message_id)
        from .messenger_uploads import MessengerUploads
        binding={'account_ref':account_ref,'conversation_id':conv['id'],'source_message_id':source_message_id,
                 'source_hash':source_hash,'source_binding':projected['binding'],'thread_id':projected['source']['thread_id']}
        provider=self._provider(account_ref)
        return MessengerUploads(self.store,self.user).stage(binding,filename=filename,mime_type=mime_type,
            data_base64=data_base64,sha256=sha256,request_id=request_id,
            max_bytes=self._upload_limit(provider))

    def upload_status(self, account_ref, conversation_id, source_message_id, *, request_id):
        # Match the original write's local authority, not current provider availability.
        account=self._account(account_ref)
        if self.principal.read_only:
            raise PermissionError('read_only_token')
        if not account['enabled'] or 'reply' not in account['capabilities']:
            raise PermissionError('account_capability_disabled')
        if not self.store.capability_enabled('send',user_id=self.user):
            raise PermissionError('user_capability_disabled')
        conv=self.store.conversation(conversation_id,user_id=self.user)
        if not conv or conv['account_ref']!=account_ref:
            raise KeyError('conversation_not_found')
        from .messenger_uploads import MessengerUploads
        scope={'account_ref':account_ref,'conversation_id':conv['id'],
               'source_message_id':source_message_id}
        return MessengerUploads.status_for(self.store,self.user,scope,request_id)

    def upload_bytes(self,account_ref,conversation_id,source_message_id,*,filename,mime_type,data,request_id):
        self._allow(account_ref,'file_upload')
        self._allow(account_ref,'file')
        conv=self._conversation(account_ref,conversation_id)
        if not self.store.route_allowed(user_id=self.user,source=conv['source'],route_id=conv['route_id']):
            raise PermissionError('route_disabled')
        projected,source_hash=self._binding(conv,source_message_id)
        binding={'account_ref':account_ref,'conversation_id':conv['id'],'source_message_id':source_message_id,
                 'source_hash':source_hash,'source_binding':projected['binding'],'thread_id':projected['source']['thread_id']}
        provider=self._provider(account_ref)
        from .messenger_uploads import MessengerUploads
        return MessengerUploads(self.store,self.user).stage_bytes(binding,filename=filename,mime_type=mime_type,
            data=data,sha256=hashlib.sha256(data).hexdigest(),request_id=request_id,
            max_bytes=self._upload_limit(provider))

    @staticmethod
    def _media_hash(projected, index):
        attachment=next((a for a in projected['media'] if a['attachment_index']==index),None)
        if not attachment or not attachment['attachment_id']:
            raise ValueError('actual_provider_attachment_id_required')
        return digest({'source_binding':projected['binding'],
                       'attachment_id':attachment['attachment_id'],'attachment_index':index})

    def _reaction_removal_supported(self, account_ref, provider):
        return provider is not None and getattr(provider, 'reaction_remove_supported', False) is True

    def safe_action(self, account_ref, conversation_id, source_message_id, action, payload, request_id):
        if action not in SAFE_ACTIONS:
            raise ValueError('safe_action_required')
        prepared = self._prepare_action(account_ref, conversation_id, source_message_id, action, payload, request_id)
        return self._execute_action(prepared)

    def click_button(self, account_ref, conversation_id, source_message_id, row, column, button_text, request_id):
        """Resolve and press one exact visible callback button, once."""
        if type(row) is not int or not 0 <= row <= 99 or type(column) is not int or not 0 <= column <= 99:
            raise ValueError('invalid_button_position')
        if not isinstance(button_text, str) or not button_text.strip() or len(button_text) > 256:
            raise ValueError('button_text_required')
        if not isinstance(request_id, str) or not re.fullmatch(r'[a-zA-Z0-9:_-]{16,128}', request_id):
            raise ValueError('request_id_required')
        self._init_actions()
        with self.store._lock:
            old = self.store._connection.execute(
                'SELECT id,envelope FROM messenger_actions WHERE user_id=? AND request_id=?',
                (self.user, request_id)).fetchone()
        intent = {'account_ref':account_ref, 'conversation_id':conversation_id,
                  'source_message_id':source_message_id, 'row':row, 'column':column,
                  'button_text':button_text}
        if old:
            envelope = json.loads(old['envelope'])
            prior = {k:envelope[k] for k in ('account_ref','conversation_id','source_message_id') if k in envelope}
            payload = envelope.get('payload') or {}
            prior |= {k:payload[k] for k in ('row','column','button_text') if k in payload}
            if prior != intent or envelope.get('action') != 'button_click':
                raise ValueError('idempotency_conflict')
            return self.get(old['id'])
        if self._account(account_ref)['provider'] != 'telegram':
            raise PermissionError('telegram_account_required')
        self._allow(account_ref, 'button_click')
        conv = self._conversation(account_ref, conversation_id)
        if conv['source'] != 'telegram' or not self.store.route_allowed(
                user_id=self.user, source=conv['source'], route_id=conv['route_id']):
            raise PermissionError('telegram_conversation_not_allowed')
        msg = self._message(conv, source_message_id)
        if not self.store.send_enabled(user_id=self.user):
            raise PermissionError('outbound_delivery_disabled')
        provider = self._provider(account_ref)
        prepare = getattr(provider, 'prepare_button_click', None)
        if not callable(prepare):
            raise PermissionError('provider_not_supported')
        resolved = prepare(conversation=conv, message=msg, row=row, column=column,
                           button_text=button_text)
        if (not isinstance(resolved, dict) or resolved.get('button_text') != button_text
                or not isinstance(resolved.get('callback_data_base64'), str)
                or not resolved['callback_data_base64']):
            raise RuntimeError('telegram_button_preflight_identity_conflict')
        payload = {'row':row, 'column':column, 'button_text':button_text,
                   'callback_data_base64':resolved['callback_data_base64']}
        return self.safe_action(account_ref, conversation_id, source_message_id,
                                'button_click', payload, request_id)

    def propose(self, account_ref, conversation_id, source_message_id, action, payload, request_id):
        if action in SAFE_ACTIONS:
            return self.safe_action(account_ref, conversation_id, source_message_id, action, payload, request_id)
        return self._prepare_action(account_ref, conversation_id, source_message_id, action, payload, request_id)

    def _prepare_action(self, account_ref, conversation_id, source_message_id, action, payload, request_id):
        if action not in OPERATIONS or action in READ_OPERATIONS: raise ValueError('invalid_action')
        self._allow(account_ref,action)
        if not isinstance(request_id,str) or not re.fullmatch(r'[a-zA-Z0-9:_-]{16,128}',request_id):
            raise ValueError('request_id_required')
        payload = self._payload(action,payload)
        if action == 'react' and payload['emoji'] == '' and not self._reaction_removal_supported(account_ref, self._provider(account_ref)):
            raise PermissionError('reaction_removal_not_supported')
        conv = self._conversation(account_ref,conversation_id)
        if 'format' in payload and conv['source'] != 'telegram':
            raise ValueError('text_format_not_supported_for_channel')
        supports_action=getattr(self._provider(account_ref),'supports_action',None)
        if callable(supports_action) and supports_action(action,conv) is False:
            raise PermissionError('provider_not_supported_for_conversation')
        if not self.store.route_allowed(user_id=self.user, source=conv['source'],route_id=conv['route_id']):
            raise PermissionError('route_disabled')
        projected, source_hash = self._binding(conv,source_message_id)
        if action=='edit' and (projected['source']['direction']!='outgoing' or projected['text']!=payload['expected_text']):
            raise ValueError('own_current_message_required')
        media_hash = ''
        if action in {'sticker','file'} and 'upload_id' not in payload:
            media, _ = self._binding(conv,payload['media_message_id'])
            media_hash = self._media_hash(media,payload['attachment_index'])
        envelope = {'schema':SCHEMA, 'user_id':self.user, 'account_ref':account_ref,
                    'conversation_id':conv['id'],'peer_id':str(conv['peer_id']), 'channel':self._account(account_ref)['provider'],
                    'source_message_id':source_message_id, 'source_provider_message_id':projected['source']['provider_message_id'],
                    'source_hash':source_hash,'source_binding':projected['binding'],
                    'thread_id':projected['source']['thread_id'],
                    'action':action,'payload':payload,'media_hash':media_hash,'request_id':request_id}
        upload=None
        if 'upload_id' in payload:
            self._allow(account_ref,'file_upload')
            from .messenger_uploads import MessengerUploads,upload_binding
            upload=MessengerUploads(self.store,self.user)
            envelope['payload']={**payload,**upload.metadata(payload['upload_id'],upload_binding(envelope))}
        action_id = 'action_'+hashlib.sha256((self.user+'\0'+request_id).encode()).hexdigest()
        envelope['action_id'] = action_id
        action_hash = digest(envelope)
        self._init_actions()
        with self.store._lock, self.store._connection:
            self.store._connection.execute('BEGIN IMMEDIATE')
            row = self.store._connection.execute('SELECT hash FROM messenger_actions WHERE user_id=? AND id=?',
                                                (self.user,action_id)).fetchone()
            if row and row['hash']!=action_hash: raise ValueError('idempotency_conflict')
            if not row:
                if upload is not None: upload.bind(payload['upload_id'],action_id)
                self.store._connection.execute('INSERT INTO messenger_actions '
                    '(user_id,id,request_id,envelope,hash,status,created_at) VALUES (?,?,?,?,?,?,?)',
                    (self.user,action_id,request_id,canonical(envelope).decode(),action_hash,'proposed',time.time()))
        return self.get(action_id)

    @staticmethod
    def _telegram_admin_payload(operation, payload):
        if not isinstance(payload,dict): raise ValueError('payload_must_be_object')
        schemas={
            'group_create':{'title','participant_ids'},
            'group_invite':{'conversation_id','participant_id'},
            'group_remove':{'conversation_id','participant_id','ban_on_supergroup'},
            'channel_create':{'title','about'},
            'channel_delete':{'conversation_id','confirmation_phrase'},
        }
        if operation not in schemas or set(payload)-schemas[operation]:
            raise ValueError('invalid_telegram_admin_payload')
        value=dict(payload)
        if operation in {'group_create','channel_create'}:
            title=value.get('title')
            if not isinstance(title,str) or not title.strip() or len(title)>128: raise ValueError('title_required')
            value['title']=title.strip()
        if operation=='group_create':
            users=value.get('participant_ids')
            if not isinstance(users,list) or not 1<=len(users)<=50: raise ValueError('participant_ids_required')
            if any(not isinstance(v,str) or not re.fullmatch(r'(?:[1-9][0-9]*|@[A-Za-z][A-Za-z0-9_]{4,31})',v) for v in users):
                raise ValueError('exact_telegram_user_ids_or_usernames_required')
            if len(set(users))!=len(users): raise ValueError('duplicate_participant')
            value['participant_ids']=users
        if operation=='channel_create':
            about=value.get('about','')
            if not isinstance(about,str) or len(about)>255: raise ValueError('invalid_channel_about')
            value={'title':value['title'].strip(),'about':about,'private':True,'broadcast':True}
        if operation in {'group_invite','group_remove','channel_delete'}:
            cid=value.get('conversation_id')
            if not isinstance(cid,str) or not cid: raise ValueError('conversation_id_required')
        if operation in {'group_invite','group_remove'}:
            uid=value.get('participant_id')
            if not isinstance(uid,str) or not re.fullmatch(r'[1-9][0-9]*',uid):
                raise ValueError('exact_telegram_user_id_required')
        if operation=='group_remove':
            if type(value.get('ban_on_supergroup',False)) is not bool: raise ValueError('ban_flag_must_be_boolean')
        if operation=='channel_delete':
            if not isinstance(value.get('confirmation_phrase'),str) or not value['confirmation_phrase']:
                raise ValueError('channel_delete_phrase_required')
        return value

    def create_telegram(self, account_ref, operation, payload, request_id):
        if operation not in TELEGRAM_CREATE_OPERATIONS:
            raise ValueError('telegram_creation_operation_required')
        if not isinstance(account_ref, str) or not re.fullmatch(r'telegram:[1-9][0-9]*', account_ref):
            raise ValueError('stable_telegram_account_ref_required')
        action = self._prepare_telegram_admin(account_ref, operation, payload, request_id)
        return self._execute_action(action)

    def propose_telegram_admin(self, account_ref, operation, payload, request_id):
        if operation in TELEGRAM_CREATE_OPERATIONS:
            raise ValueError('use_telegram_admin_create')
        return self._prepare_telegram_admin(account_ref, operation, payload, request_id)

    def _prepare_telegram_admin(self, account_ref, operation, payload, request_id):
        if operation not in TELEGRAM_ADMIN_OPERATIONS: raise ValueError('invalid_telegram_admin_operation')
        account=self._account(account_ref)
        caps=self.capabilities(account_ref)['telegram_admin']
        if not caps['allowed']: raise PermissionError(caps['reason'])
        if operation not in caps['actions']:
            raise PermissionError('provider_not_supported')
        if account['provider']!='telegram' or not account['enabled']:
            raise PermissionError('telegram_account_required')
        if not isinstance(request_id,str) or not re.fullmatch(r'[a-zA-Z0-9:_-]{16,128}',request_id):
            raise ValueError('request_id_required')
        value=self._telegram_admin_payload(operation,payload)
        self._init_actions()
        with self.store._lock:
            existing=self.store._connection.execute('SELECT id,envelope FROM messenger_actions WHERE user_id=? AND request_id=?',(self.user,request_id)).fetchone()
        if existing:
            old=json.loads(existing['envelope'])
            old_payload={k:v for k,v in old.get('payload',{}).items() if k not in {'prepared','peer_id','conversation_kind'}}
            if old.get('account_ref')!=account_ref or old.get('operation')!=operation or old_payload!=value:
                raise ValueError('idempotency_conflict')
            return self.get(existing['id'])
        conversation=None
        if 'conversation_id' in value:
            conversation=self._conversation(account_ref,value['conversation_id'])
            if conversation.get('source')!='telegram': raise ValueError('telegram_conversation_required')
            value['peer_id']=str(conversation['peer_id'])
            value['conversation_kind']=str(conversation.get('conversation_kind') or 'unknown')
        outbox=getattr(self.service,'telegram_outbox',None)
        rust_group_create = self._registered_group_create(account_ref, operation)
        try:
            if rust_group_create:
                prepared = self._group_create_connector(account_ref, 'prepare', value)
            else:
                prepared=outbox.telegram_admin_prepare(account_ref=account_ref,operation=operation,payload=value)
        except DeliveryNotSubmittedError as error:
            raise ValueError('telegram_admin_preflight_refused') from error
        except (OSError,RuntimeError) as error:
            raise ValueError('telegram_admin_preflight_unavailable') from error
        if (not isinstance(prepared,dict) or prepared.get('account_id')!=account_ref
                or prepared.get('operation')!=operation):
            raise ValueError('telegram_admin_preflight_identity_conflict')
        value['prepared']=prepared.get('resolved',{})
        if operation=='channel_delete':
            peer=str(value.get('peer_id') or '')
            expected=f'DELETE CHANNEL {peer}'
            if value['confirmation_phrase']!=expected: raise ValueError('channel_delete_phrase_mismatch')
            if value.get('conversation_kind')!='channel': raise ValueError('broadcast_channel_required')
        if operation in {'group_invite','group_remove'} and value.get('conversation_kind') not in {'group','channel'}:
            raise ValueError('group_or_supergroup_required')
        envelope={'schema':SCHEMA,'user_id':self.user,'account_ref':account_ref,'channel':'telegram',
            'conversation_id':conversation['id'] if conversation else '', 'peer_id':str(value.get('peer_id') or ''),
            'action':'telegram_admin','operation':operation,'payload':value,'request_id':request_id}
        if rust_group_create:
            envelope['telegram_admin_transport'] = 'rust'
        action_id='action_'+hashlib.sha256((self.user+'\0'+request_id).encode()).hexdigest()
        envelope['action_id']=action_id
        action_hash=digest(envelope)
        self._init_actions()
        with self.store._lock,self.store._connection:
            self.store._connection.execute('BEGIN IMMEDIATE')
            row=self.store._connection.execute('SELECT hash FROM messenger_actions WHERE user_id=? AND id=?',(self.user,action_id)).fetchone()
            if row and row['hash']!=action_hash: raise ValueError('idempotency_conflict')
            if not row:
                self.store._connection.execute('INSERT INTO messenger_actions (user_id,id,request_id,envelope,hash,status,created_at) VALUES (?,?,?,?,?,?,?)',
                    (self.user,action_id,request_id,canonical(envelope).decode(),action_hash,'proposed',time.time()))
        return self.get(action_id)

    def propose_dion_creation(self, account_ref, operation, payload, request_id):
        if operation not in DION_CREATE_OPERATIONS: raise ValueError('invalid_dion_creation_operation')
        caps = self._dion_creation_capability(account_ref)
        if not caps['allowed']: raise PermissionError(caps['reason'])
        if not isinstance(request_id,str) or not re.fullmatch(r'[a-zA-Z0-9:_-]{16,128}',request_id):
            raise ValueError('request_id_required')
        if not isinstance(payload,dict) or set(payload)-{'title','participant_ids'}:
            raise ValueError('invalid_dion_creation_payload')
        title=payload.get('title')
        if not isinstance(title,str) or not title.strip() or len(title.strip())>128:
            raise ValueError('title_required')
        users=payload.get('participant_ids',[])
        if (not isinstance(users,list) or len(users)>50
                or any(not isinstance(v,str) or not re.fullmatch(r'[A-Za-z0-9_-]{1,160}',v) for v in users)
                or len(set(users))!=len(users)):
            raise ValueError('exact_dion_participant_ids_required')
        envelope={'schema':SCHEMA,'user_id':self.user,'account_ref':account_ref,'channel':'dion',
                  'conversation_id':'','peer_id':'','action':'dion_create','operation':operation,
                  'payload':{'title':title.strip(),'participant_ids':users},'request_id':request_id}
        action_id='action_'+hashlib.sha256((self.user+'\0'+request_id).encode()).hexdigest()
        envelope['action_id']=action_id
        action_hash=digest(envelope)
        self._init_actions()
        with self.store._lock,self.store._connection:
            self.store._connection.execute('BEGIN IMMEDIATE')
            row=self.store._connection.execute('SELECT hash FROM messenger_actions WHERE user_id=? AND id=?',(self.user,action_id)).fetchone()
            if row and row['hash']!=action_hash: raise ValueError('idempotency_conflict')
            if not row:
                self.store._connection.execute('INSERT INTO messenger_actions (user_id,id,request_id,envelope,hash,status,created_at) VALUES (?,?,?,?,?,?,?)',
                    (self.user,action_id,request_id,canonical(envelope).decode(),action_hash,'proposed',time.time()))
        return self.get(action_id)

    # REMOVE_AFTER 2027-03-21: retire the DION creation path with an uncorrelatable lost native POST ID.
    # Replace it with provider-supported request identity/readback or a durable, native-correlated connector receipt; never guess by title or replay an unproven mutation.
    def _execute_dion_creation(self, action):
        e=action['envelope']; action_id=action['id']
        caps=self._dion_creation_capability(e['account_ref'])
        if not caps['allowed']: raise PermissionError(caps['reason'])
        if action['status']=='accepted':
            return action
        if action['status']=='sending': raise ValueError('delivery_uncertain_do_not_retry')
        provider=self._provider(e['account_ref'])
        if not provider or getattr(provider,'account_ref',None)!=e['account_ref']:
            raise ValueError('provider_account_conflict')
        with self.store._lock,self.store._connection:
            self.store._connection.execute('BEGIN IMMEDIATE')
            changed=self.store._connection.execute("UPDATE messenger_actions SET status='sending' WHERE user_id=? AND id=? AND status='proposed'",(self.user,action_id)).rowcount
            if changed!=1: raise ValueError('delivery_claim_conflict')
            self._start_readback(provider,e)
        try:
            result=provider.execute_creation(e)
            self._validate_mutation_receipt(provider,e,result)
        except DeliveryNotSubmittedError:
            with self.store._lock,self.store._connection:
                self._clear_readback(action_id)
                self.store._connection.execute("UPDATE messenger_actions SET status='proposed' WHERE user_id=? AND id=? AND status='sending'",(self.user,action_id))
            raise
        except Exception:
            pending=self.get(action_id)
            if pending.get('reconciliation')!='pending': raise
            return self._readback_action(pending,provider,allow_retry=True)
        pending=self.get(action_id)
        if pending.get('reconciliation')=='pending':
            self._save_candidate(action_id,result)
            return self._readback_action(self.get(action_id),provider)
        return self._finish_mutation(action,provider,result)

    def _registered_group_create(self, account, operation):
        registry = getattr(self.service, 'connector_registry', None)
        return operation == 'group_create' and registry is not None and registry.has_account(self.user, account)

    def _group_create_connector(self, account, phase, payload, request_id=None):
        try:
            return self.service.connector_registry.execute(
                self.user, account, 'group_create', {'phase': phase, 'payload': payload}, request_id)
        except ConnectorError as error:
            if error.effect == 'none':
                raise DeliveryNotSubmittedError(str(error)) from error
            raise RuntimeError('telegram_admin_provider_unavailable') from error

    def _reconcile_group_create(self, action, *, submit=False):
        envelope = action['envelope']
        account, action_id = envelope['account_ref'], action['id']
        if submit:
            with self.store._lock, self.store._connection:
                updated = self.store._connection.execute(
                    "UPDATE messenger_actions SET status='sending' WHERE user_id=? AND id=? AND status='proposed'",
                    (self.user, action_id)).rowcount
            # If someone else claimed the action, this call only reads the connector journal.
            submit = updated == 1
        try:
            result = self._group_create_connector(
                account, 'execute' if submit else 'status', envelope['payload'] if submit else {}, action_id)
        except DeliveryNotSubmittedError:
            if submit:
                with self.store._lock, self.store._connection:
                    self.store._connection.execute(
                        "UPDATE messenger_actions SET status='proposed' WHERE user_id=? AND id=? AND status='sending'",
                        (self.user, action_id))
                raise
            return self.get(action_id)
        except RuntimeError:
            return self.get(action_id)
        if (result.get('ok') is not True or result.get('account_id') != account
                or result.get('operation') != 'group_create' or result.get('receipt') != f'telegram-admin:{action_id}'):
            return self.get(action_id)
        complete = (result.get('status') in {'complete', 'partial'}
                    and re.fullmatch(r'-[1-9][0-9]*', str(result.get('peer_id') or ''))
                    and result.get('conversation_kind') == 'group' and isinstance(result.get('title'), str)
                    and bool(result['title'].strip()))
        receipt = {'account_ref': account, 'operation': 'group_create', 'peer_id': result.get('peer_id', ''),
                   'status': result['status'] if complete else 'unknown', 'receipt': result['receipt'],
                   'result': {key: result[key] for key in
                              ('title','conversation_kind','missing_invitees','participant_ids','error') if key in result}}
        if complete:
            self.store.create_conversation('telegram', result['title'], user_id=self.user,
                account_ref=account, peer_id=result['peer_id'], conversation_kind='group', route_id='telegram')
        with self.store._lock, self.store._connection:
            self.store._connection.execute(
                "UPDATE messenger_actions SET status=?,receipt=? WHERE user_id=? AND id=? AND status='sending'",
                ('accepted' if complete else 'sending', canonical(receipt).decode(), self.user, action_id))
        return self.get(action_id)

    @staticmethod
    def _supports_readback(provider, envelope):
        reader = getattr(provider, 'readback_mutation', None)
        supports = getattr(provider, 'supports_mutation_readback', None)
        return callable(reader) and callable(supports) and supports(envelope) is True

    def _start_readback(self, provider, envelope):
        # Called inside the same transaction that claims the mutation.
        if self._supports_readback(provider, envelope):
            self.store._connection.execute(
                "INSERT INTO messenger_mutation_readback (user_id,action_id,state) "
                "VALUES (?,?,'pending') ON CONFLICT(user_id,action_id) DO NOTHING",
                (self.user, envelope['action_id']))
            from .mutation_readback_schedule import begin_write
            # A background write retry may use only an actual unscoped
            # approval. Token/scoped grants and old rows are read-only here.
            retry_authorized = (not self.principal.read_only
                and self.principal.token_id is None
                and self.principal.messenger_accounts is None
                and self.principal.messenger_grants is None)
            begin_write(self.store._connection,self.user,envelope['action_id'],
                        self._readback_owner,time.time(),retry_authorized)

    def _save_candidate(self, action_id, result):
        with self.store._lock, self.store._connection:
            return self.store._connection.execute(
                "UPDATE messenger_mutation_readback SET candidate=? "
                "WHERE user_id=? AND action_id=? AND state='pending' AND candidate=''",
                (canonical(result).decode(), self.user, action_id)).rowcount == 1

    def _clear_readback(self, action_id):
        # Only used when provider proves no request was submitted.
        self.store._connection.execute(
            "DELETE FROM messenger_mutation_readback WHERE user_id=? AND action_id=? "
            "AND state='pending' AND candidate=''", (self.user, action_id))
        self.store._connection.execute(
            "DELETE FROM messenger_mutation_readback_schedule WHERE user_id=? AND action_id=?",
            (self.user,action_id))

    def _validate_mutation_receipt(self, provider, e, result):
        if (not isinstance(result,dict) or result.get('account_ref')!=e['account_ref']
                or not result.get('receipt')):
            raise RuntimeError('provider_receipt_identity_conflict')
        if e['action'] in {'telegram_admin','dion_create'}:
            if (result.get('operation')!=e['operation']
                    or result.get('status') not in {'complete','partial'}
                    or (e.get('peer_id') and str(result.get('peer_id'))!=e['peer_id'])):
                raise RuntimeError('provider_admin_receipt_identity_conflict')
            if e['action']=='dion_create':
                kind='GROUP' if e['operation']=='group_create' else 'CHANNEL'
                if (result.get('conversation_type')!=kind
                        or not re.fullmatch(r'[A-Za-z0-9_-]{1,160}',str(result.get('peer_id') or ''))):
                    raise RuntimeError('dion_creation_receipt_identity_conflict')
            return
        if str(result.get('peer_id'))!=e['peer_id']:
            raise RuntimeError('provider_receipt_identity_conflict')
        mid = result.get('provider_message_id')
        valid_id = isinstance(mid,str) and bool(re.fullmatch(r'[1-9][0-9]*',mid))
        from .connector_contract import MessengerConnector
        if isinstance(provider, MessengerConnector) and e['channel'] not in {'telegram', 'max', 'vk'}:
            valid_id = isinstance(mid, str) and bool(re.fullmatch(r'[^\s\x00-\x1f\x7f]{1,256}', mid))
        if e['channel']=='dion':
            valid_id = isinstance(mid,str) and bool(re.fullmatch(r'[A-Za-z0-9_-]{1,160}',mid))
        if e['channel']=='gmail':
            from .messenger_email import mail_id
            valid_id = mail_id(mid) and '@' in mid
        if e['action'] in {'reply','edit','sticker','file'} and not valid_id:
            raise RuntimeError('provider_receipt_id_required')
        if e['action']=='edit' and mid!=e['source_provider_message_id']:
            raise RuntimeError('edit_receipt_id_conflict')

    def _finish_mutation(self, action, provider, result, *, reconciliation=None):
        e, action_id = action['envelope'], action['id']
        with self.store._lock,self.store._connection:
            changed = self.store._connection.execute(
                "UPDATE messenger_actions SET status='accepted',receipt=? "
                "WHERE user_id=? AND id=? AND status='sending'",
                (canonical(result).decode(),self.user,action_id)).rowcount
            if changed and reconciliation is not None:
                self.store._connection.execute(
                    "UPDATE messenger_mutation_readback SET state=? "
                    "WHERE user_id=? AND action_id=? AND state='pending'",
                    (reconciliation,self.user,action_id))
                self.store._connection.execute(
                    "DELETE FROM messenger_mutation_readback_schedule WHERE user_id=? AND action_id=?",
                    (self.user,action_id))
            if changed and 'upload_id' in e['payload']:
                self.store._connection.execute(
                    'UPDATE messenger_uploads SET data=NULL WHERE user_id=? AND id=?',
                    (self.user,e['payload']['upload_id']))
        if changed:
            name = 'project_creation' if e['action']=='dion_create' else 'project_receipt'
            projector = getattr(provider,name,None)
            if callable(projector):
                try: projector(e,result)
                except Exception: pass
        return self.get(action_id)

    def _readback_action(self, action, provider=None, *, allow_retry=False,
                         lease_owner=None, clock=time.time, retry_guard=None):
        from .mutation_readback_schedule import acquire, release
        if action.get('reconciliation') != 'pending' or action['status'] != 'sending':
            return action
        owner=lease_owner or self._readback_owner
        if not acquire(self.store,self.user,action['id'],owner,clock()):
            return self.get(action['id'])
        try:
            return self._readback_owned(self.get(action['id']),provider,
                                        allow_retry=allow_retry,lease_owner=owner,clock=clock,retry_guard=retry_guard)
        finally:
            release(self.store,self.user,action['id'],owner,clock())

    def _readback_owned(self, action, provider=None, *, allow_retry=False, lease_owner, clock, retry_guard=None):
        from .mutation_readback_schedule import owns
        e = action['envelope']
        if action.get('reconciliation') != 'pending' or action['status'] != 'sending':
            return action
        provider = provider or self._provider(e['account_ref'])
        if (provider is None or getattr(provider,'account_ref',None)!=e['account_ref']
                or not self._supports_readback(provider,e)):
            return action
        candidate = action.get('pending_receipt')
        try:
            result = provider.readback_mutation(e, candidate)
        except Exception:
            result = None
        if result is None:
            # Protocol-specific acknowledgement can itself establish the
            # effect (e.g. accepted by SMTP, not delivered to recipient).
            # It is never labeled verified by a counter-read.
            authority = getattr(provider,'authoritative_mutation_ack',None)
            if candidate is not None and callable(authority) and owns(
                    self.store,self.user,action['id'],lease_owner,clock()):
                try:
                    self._validate_mutation_receipt(provider,e,candidate)
                    if authority(e,candidate) is True:
                        return self._finish_mutation(action,provider,candidate,
                                                     reconciliation='acknowledged')
                except Exception:
                    pass
            return self.get(action['id'])
        try:
            if isinstance(result,dict) and result.get('outcome')=='not_applied':
                # Only a positive native non-application proof and a provider
                # that explicitly reuses the same idempotency key can retry.
                # A read-only status call NEVER invokes this retry.
                retry=getattr(provider,'retry_mutation',None)
                if (not allow_retry or candidate is not None or not callable(retry)
                        or result.get('account_ref')!=e['account_ref']
                        or result.get('action_id')!=action['id']
                        or not owns(self.store,self.user,action['id'],lease_owner,clock())):
                    return self.get(action['id'])
                if retry_guard is not None and not retry_guard():
                    return self.get(action['id'])
                with self.store._lock,self.store._connection:
                    claimed=self.store._connection.execute(
                        "UPDATE messenger_mutation_readback SET retry_claimed=1 "
                        "WHERE user_id=? AND action_id=? AND state='pending' "
                        "AND candidate='' AND retry_claimed=0 AND EXISTS("
                        "SELECT 1 FROM messenger_mutation_readback_schedule s WHERE "
                        "s.user_id=? AND s.action_id=? AND s.lease_owner=? AND s.lease_until>?)",
                        (self.user,action['id'],self.user,action['id'],lease_owner,clock())).rowcount
                if claimed != 1:
                    return self.get(action['id'])
                try:
                    retried=retry(e)
                    self._validate_mutation_receipt(provider,e,retried)
                    self._save_candidate(action['id'],retried)
                except Exception:
                    pass
                return self._readback_owned(self.get(action['id']),provider,
                                            lease_owner=lease_owner,clock=clock)
            self._validate_mutation_receipt(provider,e,result)
            if candidate is not None:
                for key in ('provider_message_id','peer_id','operation'):
                    if candidate.get(key) is not None and candidate[key]!=result.get(key):
                        raise RuntimeError('mutation_readback_identity_conflict')
        except Exception:
            # A failed read cannot invalidate an ACK or permit another write.
            return self.get(action['id'])
        if not owns(self.store,self.user,action['id'],lease_owner,clock()):
            return self.get(action['id'])
        return self._finish_mutation(action,provider,result,reconciliation='verified')

    def _background_retry_allowed(self, action):
        """Recheck current unscoped policy; never retry a held question/admin."""
        e=action['envelope']
        try:
            if e['action'] not in {'reply','edit','react','sticker','file'}:
                return False
            if not self.store.send_enabled(user_id=self.user):
                return False
            self._allow(e['account_ref'],e['action'])
            conv=self._conversation(e['account_ref'],e['conversation_id'])
            if str(conv['peer_id'])!=e['peer_id'] or not self.store.route_allowed(
                    user_id=self.user,source=conv['source'],route_id=conv['route_id']):
                return False
            with self.store._lock:
                self._source_still_current(conv,e)
                if self.store._table_exists('question_coordination'):
                    held=self.store._connection.execute("""
                        SELECT 1 FROM question_coordination
                        WHERE user_id=? AND account_ref=? AND conversation_id=?
                          AND message_id=? AND tenant='userio' LIMIT 1
                        """,(self.user,e['account_ref'],e['conversation_id'],
                             e['source_message_id'])).fetchone()
                    if held is not None:
                        return False
            return True
        except Exception:
            return False

    def action_status(self, action_id):
        action = self.get(action_id)
        e = action['envelope']
        if action['status'] == 'sending' and e.get('telegram_admin_transport') == 'rust' and self._registered_group_create(
                e['account_ref'], e.get('operation')):
            return self._reconcile_group_create(action)
        return self._readback_action(action)

    def get(self, action_id):
        self._init_actions()
        with self.store._lock:
            row = self.store._connection.execute('SELECT * FROM messenger_actions WHERE user_id=? AND id=?',
                                                (self.user,action_id)).fetchone()
        if row is None: raise KeyError('action_not_found')
        e = json.loads(row['envelope'])
        self._allow(e['account_ref'],'read')
        outcome = {'id':row['id'],'hash':row['hash'],'status':row['status'], 'created_at':row['created_at'],
                   'envelope':e,'receipt':json.loads(row['receipt']) if row['receipt'] else None}
        with self.store._lock:
            verification = self.store._connection.execute(
                'SELECT state,candidate FROM messenger_mutation_readback WHERE user_id=? AND action_id=?',
                (self.user,action_id)).fetchone()
        if verification is not None:
            outcome['reconciliation'] = verification['state']
            if verification['state']=='pending':
                outcome['pending_receipt'] = json.loads(verification['candidate']) if verification['candidate'] else None
        return outcome

    def approve(self, action_id, expected_hash, confirm, question=None):
        if confirm is not True: raise ValueError('exact_confirmation_required')
        action = self.get(action_id)
        if expected_hash != action['hash']: raise ValueError('action_snapshot_conflict')
        return self._execute_action(action, question_proof=question)

    def _execute_action(self, action, question_proof=None):
        action_id = action['id']; e = action['envelope']
        if action['status']=='sending' and action.get('reconciliation')=='pending':
            return self._readback_action(action)
        if e.get('action')=='dion_create':
            if question_proof is not None: raise ValueError('question_proof_not_supported_for_action')
            return self._execute_dion_creation(action)
        if e.get('action')=='telegram_admin':
            caps = self.capabilities(e['account_ref'])['telegram_admin']
            if not caps['allowed']:
                raise PermissionError(caps['reason'])
            if e['operation'] not in caps['actions']:
                raise PermissionError('provider_not_supported')
        else:
            self._allow(e['account_ref'],e['action'])
        if action['status']=='accepted': return action
        admin_recovery=(action['status']=='sending' and e.get('action')=='telegram_admin')
        if action['status']=='sending' and not admin_recovery: raise ValueError('delivery_uncertain_do_not_retry')
        if e['action'] == 'telegram_admin' and e['operation'] == 'group_create':
            rust = self._registered_group_create(e['account_ref'], e['operation'])
            if rust != (e.get('telegram_admin_transport') == 'rust'):
                raise ValueError('telegram_admin_transport_changed')
            if rust:
                return self._reconcile_group_create(action, submit=not admin_recovery)
        if e['action']=='telegram_admin':
            provider=self._provider(e['account_ref'])
            if provider is None or getattr(provider,'account_ref',None)!=e['account_ref']:
                raise ValueError('provider_account_conflict')
            if e.get('conversation_id'):
                conv=self._conversation(e['account_ref'],e['conversation_id'])
                if str(conv.get('peer_id'))!=e['peer_id'] or str(conv.get('conversation_kind'))!=e['payload'].get('conversation_kind'):
                    raise ValueError('telegram_admin_target_changed')
            if not admin_recovery:
                with self.store._lock,self.store._connection:
                    self.store._connection.execute('BEGIN IMMEDIATE')
                    changed=self.store._connection.execute("UPDATE messenger_actions SET status='sending' WHERE user_id=? AND id=? AND status='proposed'",(self.user,action_id)).rowcount
                    if changed!=1: raise ValueError('delivery_claim_conflict')
                    self._start_readback(provider,e)
            try:
                result=provider.execute_telegram_admin(e)
                self._validate_mutation_receipt(provider,e,result)
            except DeliveryNotSubmittedError:
                if admin_recovery: raise
                with self.store._lock,self.store._connection:
                    self._clear_readback(action_id)
                    self.store._connection.execute("UPDATE messenger_actions SET status='proposed' WHERE user_id=? AND id=? AND status='sending'",(self.user,action_id))
                raise
            except Exception:
                pending=self.get(action_id)
                if pending.get('reconciliation')!='pending': raise
                return self._readback_action(pending,provider,allow_retry=True)
            pending=self.get(action_id)
            if pending.get('reconciliation')=='pending':
                self._save_candidate(action_id,result)
                return self._readback_action(self.get(action_id),provider)
            return self._finish_mutation(action,provider,result)
        conv = self._conversation(e['account_ref'],e['conversation_id'])
        if str(conv['peer_id'])!=e['peer_id'] or not self.store.route_allowed(
                user_id=self.user,source=conv['source'],route_id=conv['route_id']):
            raise ValueError('route_or_peer_conflict')
        provider = self._provider(e['account_ref'])
        if provider is None or getattr(provider,'account_ref',None)!=e['account_ref']:
            raise ValueError('provider_account_conflict')
        question_runtime = getattr(self.service, 'question_runtime', None)
        if (question_runtime is None and e.get('source_message_id')
                and self.store._table_exists('question_coordination')):
            # Stdio MCP and other in-process Messenger entrypoints can exist
            # without the HTTP-installed runtime. A claimed source must never
            # fall through to provider.execute merely because that guard is
            # absent in this transport.
            with self.store._lock:
                held = self.store._connection.execute("""
                    SELECT 1 FROM question_coordination
                    WHERE user_id=? AND account_ref=? AND conversation_id=?
                      AND message_id=? AND tenant='userio' LIMIT 1
                """, (self.user, e.get('account_ref'),
                      e.get('conversation_id'), e.get('source_message_id'))).fetchone()
            if held is not None:
                raise PermissionError('claimed_question_runtime_unavailable')
        question_receipt_context = None
        if e['action'] == 'reply' and question_runtime is not None:
            # Exactly one already human-approved original action may reach
            # the existing QuestionRuntime UNKNOWN-before-provider fence.
            question_receipt_context = question_runtime.before_existing_messenger_send(
                self.principal, e, question_proof)
        elif question_proof is not None:
            raise ValueError('question_proof_not_supported_for_action')
        elif (question_runtime is not None
              and question_runtime._question_for_action(self.principal, e) is not None):
            # A second media/edit/reaction send attached to the SAME original
            # question cannot escape through another Messenger operation.
            raise PermissionError('question_non_reply_action_requires_review')
        with self.store._lock, self.store._connection:
            # Lock the writer before reading source/claiming: a concurrent
            # source update cannot slip between the snapshot and the claim.
            self.store._connection.execute('BEGIN IMMEDIATE')
            self._source_still_current(conv,e)
            changed = self.store._connection.execute("UPDATE messenger_actions SET status='sending' "
                "WHERE user_id=? AND id=? AND status='proposed'",(self.user,action_id)).rowcount
            if changed!=1: raise ValueError('delivery_claim_conflict')
            self._start_readback(provider,e)
        try:
            result = provider.execute(e)
            self._validate_mutation_receipt(provider,e,result)
        except DeliveryNotSubmittedError:
            with self.store._lock, self.store._connection:
                self._clear_readback(action_id)
                self.store._connection.execute("UPDATE messenger_actions SET status='proposed' WHERE user_id=? AND id=? AND status='sending'",
                                               (self.user,action_id))
            raise
        except Exception:
            pending = self.get(action_id)
            if pending.get('reconciliation') != 'pending':
                raise
            return self._readback_action(pending,provider,allow_retry=True)
        pending = self.get(action_id)
        if pending.get('reconciliation') == 'pending':
            self._save_candidate(action_id,result)
            outcome = self._readback_action(self.get(action_id),provider)
        else:
            outcome = self._finish_mutation(action,provider,result)
        # Other failures keep the durable sending state. Never infer rejection
        # from a timeout or retry a mutation that could have reached a provider.
        if question_receipt_context is not None and outcome['status']=='accepted':
            try:
                q = question_runtime.after_existing_messenger_receipt(
                    self.principal, question_receipt_context)
                outcome['question_reconciliation'] = {
                    'state': q['delivery_state'], 'receipt_ref': q.get('receipt_ref')}
            except (PermissionError, ValueError, KeyError):
                # Provider acceptance is already durable. The existing exact
                # receipt can be reconciled later, never replayed.
                outcome['question_reconciliation'] = {'state': 'requires_review'}
        return outcome


def dispatch(store, service, principal, name, arguments):
    api = Messenger(store,service,principal)
    op = name.removeprefix('userio.messenger.')
    try:
        if op in {'account_read','account_write'}:
            from .account_operations import run
            return run(api, op, **arguments)
        if principal.read_only and op not in {'capabilities','history','has_contacted','get','resolve','media','events'}:
            raise PermissionError('read_only_token')
        if op == 'capabilities': return {'ok':True,**api.capabilities(**arguments)}
        if op == 'history': return {'ok':True,**api.history(**arguments)}
        if op == 'has_contacted':
            from .contact_check import has_contacted
            return {'ok':True, **has_contacted(api, **arguments)}
        if op == 'resolve': return {'ok':True,**api.resolve(**arguments)}
        if op == 'media': return {'ok':True,**api.media(**arguments)}
        if op == 'events': return {'ok':True,**api.events(**arguments)}
        if op == 'upload': return {'ok':True,'upload':api.upload(**arguments)}
        if op == 'upload_status': return {'ok':True,'upload':api.upload_status(**arguments)}
        if op == 'safe_action': return {'ok':True,'action':api.safe_action(**arguments)}
        if op == 'button_click': return {'ok':True,'action':api.click_button(**arguments)}
        if op == 'propose': return {'ok':True,'action':api.propose(**arguments)}
        if op == 'dion_admin.propose': return {'ok':True,'action':api.propose_dion_creation(**arguments)}
        if op == 'telegram_admin.create': return {'ok':True,'action':api.create_telegram(**arguments)}
        if op == 'telegram_admin.propose': return {'ok':True,'action':api.propose_telegram_admin(**arguments)}
        if op == 'get': return {'ok':True,'action':api.action_status(**arguments)}
        if op == 'approve': return {'ok':True,'action':api.approve(**arguments)}
        raise KeyError('unknown_messenger_operation')
    except ProviderAuthenticationRequiredError as error:
        return {'ok':False,'error':'provider_authentication_required',
                'message':error.public_message,'reconnect_required':True}
    except DeliveryNotSubmittedError as error:
        rpc_error = getattr(error.__cause__, 'rpc_error', None)
        return {'ok':False,'error':'provider_not_submitted',
                'message':('Telegram отклонил операцию. Проверьте статус того же действия.' if rpc_error
                           else 'Операция отклонена до отправки. Проверьте статус того же действия.'),
                'action_status':'proposed', **({'rpc_error':rpc_error} if rpc_error else {})}
    except AdapterNotSupported as error:
        if op == 'media':
            return {'ok':False,'error':'provider_media_unavailable'}
        return {'ok':False,'error':str(error).strip("'")}
    except (KeyError, ValueError, PermissionError) as error:
        return {'ok':False,'error':str(error).strip("'")}
    except Exception as error:
        # Safe diagnostic location only: never log provider bodies, tokens or
        # signed URLs. Preserve the durable outcome rather than hiding where
        # an unexpected read/projection error occurred.
        import logging, os
        tb=error.__traceback__
        while tb and tb.tb_next: tb=tb.tb_next
        logging.getLogger(__name__).warning('Messenger %s failed at %s:%s (%s)',op,
            os.path.basename(tb.tb_frame.f_code.co_filename) if tb else 'unknown',
            tb.tb_lineno if tb else 0,type(error).__name__)
        return {'ok':False,'error':'provider_result_unknown_read_action_status'}
