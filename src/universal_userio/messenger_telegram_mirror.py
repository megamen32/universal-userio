"""Read-only fresh pages from the existing, account-owned GramJS mirror.

No new client, session, read acknowledgement or mutation route is created.
Only IDs returned by the just-completed native page are projected as fresh.
"""
import base64
import hashlib
import json
import math
import os
import re
import time
import urllib.error
import urllib.request

from .account_connections import _NoRedirect
from .messenger import Messenger, canonical
from .contracts import DeliveryNotSubmittedError, InboxMessage, UserPrincipal


class ProviderReadUnavailable(ValueError):
    """Typed transport failure on a provider read; never carries provider details."""
    def __init__(self, code):
        super().__init__(code)


def _read_transport_guard(fn):
    """Normalize bridge transport failures on provider reads to typed errors.

    A read timeout, unreachable bridge or bridge-issued HTTP error is an
    honest, retryable condition: it must surface as ValueError the dispatch
    boundary reports as-is, not as an unexpected exception masked by the
    catch-all as provider_result_unknown_read_action_status. Validation
    ValueErrors raised inside the guarded block keep their own codes, and
    errors the function already normalized pass through untouched.
    """
    def guarded(*args, **kwargs):
        try:
            return fn(*args, **kwargs)
        except ValueError:
            raise
        except urllib.error.HTTPError as error:
            body = b''
            try:
                body = error.read(4096)
            except Exception:
                pass
            try:
                payload = json.loads(body.decode('utf-8'))
            except (UnicodeDecodeError, json.JSONDecodeError, AttributeError):
                payload = {}
            if payload.get('code') == 'AUTH_KEY_DUPLICATED':
                raise ProviderReadUnavailable('provider_read_auth_key_duplicated') from None
            if payload.get('code') == 'AUTH_KEY_UNREGISTERED':
                raise ProviderReadUnavailable('provider_read_auth_key_unregistered') from None
            raise ProviderReadUnavailable(f'provider_read_http_{error.code}') from None
        except (TimeoutError, urllib.error.URLError, ConnectionError, OSError) as error:
            code = 'provider_read_timeout' if isinstance(error, TimeoutError) else 'provider_read_unavailable'
            raise ProviderReadUnavailable(code) from None
    return guarded


class IdentityReadUnavailable(ValueError):
    """Safe typed availability receipt; never carries the username or raw provider error."""
    def __init__(self, code='UNKNOWN_NATIVE_ERROR', *, seconds=None, observed_at=None):
        reason = ('identity_rate_limited' if code in {'FLOOD_WAIT','FLOOD_PREMIUM_WAIT'} else
                  'identity_source_unavailable' if code in {'USERNAME_NOT_OCCUPIED','USERNAME_INVALID'} else
                  'identity_transport_unavailable' if code in {'TIMEOUT','ETIMEDOUT','ECONNRESET','ECONNREFUSED','TRANSPORT_ERROR'} else
                  'identity_provider_unavailable')
        observed = observed_at if type(observed_at) in (int,float) and 0<observed_at<1e12 else time.time()
        wait = seconds if type(seconds) is int and 0<seconds<2**31 else None
        self.receipt = {'reason':reason,'native_code':None if code=='TRANSPORT_ERROR' else code,
                        'retryable':reason!='identity_source_unavailable' and code not in {
                            'AUTH_KEY_UNREGISTERED','SESSION_REVOKED','USER_DEACTIVATED'},
                        'retry_after_seconds':wait,'retry_at':observed+wait if wait else None,
                        'observed_at':observed}
        super().__init__(reason)


class TelegramMirrorProvider:

    def __init__(self, service, account_ref, user_id, opener=None):
        self.service=service; self.account_ref=account_ref; self.authorized_user=user_id
        self.sender_id=account_ref.split(':',1)[1]
        self._opener=opener

    # A bound provider lives as long as the account binding: read the
    # transport and the outbox's abilities from the current configuration.
    @property
    def opener(self):
        return self._opener or urllib.request.build_opener(_NoRedirect,urllib.request.ProxyHandler({})).open

    @property
    def reaction_remove_supported(self):
        return getattr(getattr(self.service,'telegram_outbox',None),'reaction_remove_supported',False) is True

    @property
    def operations(self):
        outbox=getattr(self.service,'telegram_outbox',None)
        operations={'history','download'}
        if callable(getattr(outbox,'react',None)): operations.add('react')
        if callable(getattr(outbox,'button_click',None)) and callable(getattr(outbox,'prepare_button_click',None)):
            operations.add('button_click')
        if callable(getattr(outbox,'typing',None)): operations.add('typing')
        if callable(getattr(outbox,'edit_message',None)): operations.add('edit')
        supports_reply=getattr(outbox,'supports_reply',None)
        if callable(getattr(outbox,'reply_message',None)) or (callable(supports_reply) and supports_reply(self.account_ref)):
            operations.add('reply')
        if callable(getattr(outbox,'send_file',None)):
            operations.update({'file','file_upload'})
        return frozenset(operations)

    def upload_limit(self):
        outbox=getattr(self.service,'telegram_outbox',None)
        getter=getattr(outbox,'upload_limit',None)
        if not callable(getter):return None
        return getter(account_ref=self.account_ref)

    def supports_action(self, action, conversation):
        outbox=getattr(self.service,'telegram_outbox',None)
        if action=='button_click':
            return callable(getattr(outbox,'button_click',None)) and callable(getattr(outbox,'prepare_button_click',None))
        if action=='file':return callable(getattr(outbox,'send_file',None))
        if action=='reply':
            supports=getattr(outbox,'supports_reply',None)
            if callable(supports):
                return supports(self.account_ref,str(conversation.get('peer_id') or ''))
            return callable(getattr(outbox,'reply_message',None))
        if action!='edit': return True
        supports=getattr(outbox,'supports_edit',None)
        if callable(supports):
            return supports(self.account_ref,str(conversation.get('peer_id') or ''))
        return callable(getattr(outbox,'edit_message',None))

    def prepare_button_click(self, *, conversation, message, row, column, button_text):
        outbox=getattr(self.service,'telegram_outbox',None)
        prepare=getattr(outbox,'prepare_button_click',None)
        if not callable(prepare):
            raise DeliveryNotSubmittedError('Telegram button preflight route unavailable')
        if conversation.get('source')!='telegram' or conversation.get('account_ref')!=self.account_ref:
            raise DeliveryNotSubmittedError('Telegram button conversation identity conflict')
        messenger=Messenger(self.service._store,self.service,
            UserPrincipal(self.authorized_user,'telegram-messenger-action','user'))
        projected=messenger._project(conversation,message)
        return prepare(account_ref=self.account_ref,peer_id=str(conversation['peer_id']),
            message_id=str(projected['source']['provider_message_id']),row=row,column=column,
            button_text=button_text)

    def _supports_admin_readback(self, envelope):
        outbox=getattr(self.service,'telegram_outbox',None)
        supports=getattr(outbox,'supports_telegram_admin_status',None)
        return (envelope.get('action')=='telegram_admin'
                and envelope.get('operation') in {'group_create','group_invite','group_remove','channel_create'}
                and callable(getattr(outbox,'telegram_admin_status',None))
                and (not callable(supports) or supports()))

    def _readback_admin_mutation(self, envelope, receipt=None):
        if (not self._supports_admin_readback(envelope)
                or envelope.get('account_ref')!=self.account_ref
                or envelope.get('user_id')!=self.authorized_user
                or envelope.get('channel')!='telegram'):
            return None
        operation=envelope['operation']
        try:
            status=self.service.telegram_outbox.telegram_admin_status(
                account_ref=self.account_ref,request_id=envelope['action_id'])
        except Exception:
            return None
        if (not isinstance(status,dict) or status.get('ok') is not True
                or status.get('account_id')!=self.account_ref or status.get('operation')!=operation
                or status.get('receipt')!=f"telegram-admin:{envelope['action_id']}"
                or status.get('status') not in ('complete','partial')
                or status.get('readback_verified') is not True):
            return None
        if operation in {'group_invite','group_remove'}:
            from .rust_core_binding import store_read_evaluator
            from .telegram_member_readback import verified_member_readback
            payload = envelope['payload']
            if not verified_member_readback(operation, envelope.get('peer_id') or payload.get('peer_id'),
                    payload.get('participant_id'), payload.get('conversation_kind'),
                    payload.get('ban_on_supergroup') is True, status,
                    evaluator=store_read_evaluator(getattr(self.service, '_store', None))):
                return None
            peer = status['peer_id']
        else:
            peer=str(status.get('peer_id') or '')
            if (not re.fullmatch(r'-[1-9][0-9]*',peer)
                    or status.get('title')!=str(envelope['payload'].get('title') or '').strip()):
                return None
        return {'account_ref':self.account_ref,'operation':operation,'peer_id':peer,
                'status':status['status'],'receipt':status['receipt'],
                'result':{k:status[k] for k in ('title','conversation_kind','missing_invitees','participant_id','readback_verified') if k in status}}

    def execute_telegram_admin(self, envelope):
        if (envelope.get('action')!='telegram_admin' or envelope.get('channel')!='telegram'
                or envelope.get('account_ref')!=self.account_ref
                or envelope.get('user_id')!=self.authorized_user):
            raise DeliveryNotSubmittedError('Telegram admin account conflict')
        operation=envelope.get('operation')
        if operation not in {'group_create','group_invite','group_remove','channel_create','channel_delete'}:
            raise DeliveryNotSubmittedError('Telegram admin operation unavailable')
        outbox=getattr(self.service,'telegram_outbox',None)
        execute=getattr(outbox,'telegram_admin_execute',None)
        if not callable(execute): raise DeliveryNotSubmittedError('Telegram admin route unavailable')
        result=execute(account_ref=self.account_ref,operation=operation,payload=envelope['payload'],
                       request_id=envelope['action_id'])
        if (not isinstance(result,dict) or result.get('account_id')!=self.account_ref
                or result.get('operation')!=operation or result.get('ok') is not True
                or result.get('status') not in {'complete','partial'}
                or not isinstance(result.get('receipt'),str) or not result['receipt']):
            raise RuntimeError('Telegram admin provider receipt is invalid')
        peer_id=str(result.get('peer_id') or envelope.get('peer_id') or '')
        if operation in {'group_create','channel_create'} and not peer_id:
            raise RuntimeError('Telegram admin creation receipt has no peer')
        return {'account_ref':self.account_ref,'operation':operation,'peer_id':peer_id,
                'status':result['status'],'receipt':result['receipt'],
                'result':{k:result[k] for k in ('title','conversation_kind','missing_invitees','participant_id','readback_verified') if k in result}}

    def resolve_username(self, username):
        """Use the existing connector's username READ, never its phone/import branch."""
        if not isinstance(username,str) or not re.fullmatch(r'[A-Za-z][A-Za-z0-9_]{4,31}',username):
            raise ValueError('invalid_telegram_username')
        token=os.environ.get('USERIO_API_TOKEN','')
        if not token:raise ValueError('existing Telegram mirror credential unavailable')
        url=os.environ.get('USERIO_TELEGRAM_QR_URL','http://127.0.0.1:18095').rstrip('/')+'/resolve'
        request=urllib.request.Request(url,data=canonical({'account_id':self.account_ref,'identifier':username}),
            headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        try:
            with self.opener(request,timeout=30) as response:
                raw=response.read(65537)
        except urllib.error.HTTPError as error:
            try:
                body=json.loads(error.read(65537))
                detail=json.loads(body.get('error',''))
                allowed={'FLOOD_WAIT','FLOOD_PREMIUM_WAIT','USERNAME_NOT_OCCUPIED','USERNAME_INVALID',
                         'TIMEOUT','ETIMEDOUT','ECONNRESET','ECONNREFUSED','AUTH_KEY_UNREGISTERED',
                         'SESSION_REVOKED','USER_DEACTIVATED','INVALID_RESPONSE','UNKNOWN_NATIVE_ERROR'}
                if detail.get('schema')=='userio.identity-read-error.v1' and detail.get('code') in allowed:
                    raise IdentityReadUnavailable(detail['code'],seconds=detail.get('retry_after_seconds'),
                                                  observed_at=detail.get('observed_at')) from None
            except IdentityReadUnavailable:
                raise
            except (ValueError,TypeError,AttributeError):
                pass
            raise IdentityReadUnavailable() from None
        except (OSError,urllib.error.URLError):
            raise IdentityReadUnavailable('TRANSPORT_ERROR') from None
        if len(raw)>65536:raise ValueError('Telegram identity receipt exceeds limit')
        result=json.loads(raw)
        if (not isinstance(result,dict) or result.get('ok') is not True
                or result.get('account_id')!=self.account_ref
                or not isinstance(result.get('peer_id'),str)
                or not re.fullmatch(r'[1-9][0-9]{0,18}',result['peer_id'])
                or str(result.get('username') or '').casefold()!=username.casefold()):
            raise ValueError('Telegram identity receipt conflict')
        return {'account_ref':self.account_ref,'peer_id':result['peer_id']}

    @_read_transport_guard
    def history(self, *, peer_id, conversation_id, limit=50, cursor=''):
        before=0
        if cursor:
            try:
                if not isinstance(cursor,str) or len(cursor)>1024:raise ValueError()
                c=json.loads(base64.urlsafe_b64decode(cursor))
                if (c['account_ref'],c['conversation_id'],c['peer_id'])!=(self.account_ref,conversation_id,peer_id):raise ValueError()
                before=c['before']
                if type(before) is not int or not 0<before<2**31:raise ValueError()
            except (ValueError,TypeError,KeyError):raise ValueError('invalid Telegram native cursor') from None
        token=os.environ.get('USERIO_API_TOKEN','')
        if not token:raise ValueError('existing Telegram mirror credential unavailable')
        url=os.environ.get('USERIO_TELEGRAM_QR_URL','http://127.0.0.1:18095').rstrip('/')+'/reconcile'
        request=urllib.request.Request(url,data=canonical({'account_id':self.account_ref,
            'peer_id':peer_id,'limit':limit+1,'before_id':before,'scan':True}),
            headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with self.opener(request,timeout=30) as response:
            raw=response.read(65537)
        if len(raw)>65536:raise ValueError('Telegram page receipt exceeds limit')
        page=json.loads(raw)
        ids=page.get('message_ids')
        if (page.get('account_id'),page.get('peer_id'))!=(self.account_ref,peer_id):raise ValueError('Telegram page scope conflict')
        if (not isinstance(ids,list) or len(ids)>limit+1
                or any(type(i) is not int or not 0<i<2**31 or before and i>=before for i in ids)
                or page.get('provider_read_acknowledged') is not False):raise ValueError('invalid fresh Telegram receipt')
        unique_ids=sorted(set(ids),reverse=True)
        fetched=page.get('fetched')
        # A terminal empty native response is stronger than a short projected page.
        # Never erase a skipped native record by declaring its projection exhaustive.
        projection_complete=(type(fetched) is int and fetched==len(ids)==len(unique_ids)
            and page.get('scan') is True and type(page.get('has_more')) is bool
            and type(page.get('oldest_id')) is int
            and page['oldest_id']==min(unique_ids,default=0)
            and page['has_more']==(fetched==limit+1))
        terminal=projection_complete and fetched==0 and page['has_more'] is False
        ids=unique_ids
        api=Messenger(self.service._store,self.service,
            UserPrincipal(self.authorized_user,'mirror-reader','user',read_only=True))
        conv=api._conversation(self.account_ref,conversation_id)
        projected=[]
        for native_id in ids[:limit]:
            message=self._stored_message(conv,peer_id,str(native_id))
            value=api._project(conv,message)
            if value['source'].get('direction') not in {'incoming','outgoing'}:
                projection_complete=False
            projected.append(value)
        # Even a short native page is followed to an explicit empty response.
        # For lossy pages the cursor can continue, but the caller retains the loss.
        more=bool(ids) or page.get('has_more') is True
        boundary=ids[limit-1] if len(ids)>limit else page.get('oldest_id')
        next_cursor=''
        if more and type(boundary) is int and boundary>0:
            next_cursor=base64.urlsafe_b64encode(canonical({'account_ref':self.account_ref,
                'conversation_id':conversation_id,'peer_id':peer_id,'before':boundary})).decode()
        return {'messages':list(reversed(projected)),'next_cursor':next_cursor,
            'partial':not terminal,'exhausted':terminal,'projection_complete':projection_complete,
            'coverage':'accessible_provider_history' if terminal else 'bounded_native_history_page',
            'native_boundary':{'before_id':before,'oldest_id':page.get('oldest_id'),
                               'fetched':fetched,'terminal_empty':terminal},'observed_at':time.time(),
            'native_fetched':page.get('fetched'),'provider_read_acknowledged':False}

    @_read_transport_guard
    def message(self, *, peer_id, provider_message_id, conversation_id, read_media=False, attachment_index=0):
        """Resolve one exact native message id, live-confirmed, and project it.

        The provider view must still show this id for this peer: the stored row
        is only the projected content of that confirmed native record, never a
        stand-in for a message the provider no longer has.
        """
        if not isinstance(peer_id,str) or not re.fullmatch(r'-?[1-9][0-9]*',peer_id):
            raise ValueError('exact_peer_required')
        if not isinstance(provider_message_id,str) or not re.fullmatch(r'[1-9][0-9]*',provider_message_id):
            raise ValueError('exact_provider_message_id_required')
        if type(attachment_index) is not int or attachment_index<0:
            raise ValueError('invalid_attachment_index')
        native_id=int(provider_message_id)
        token=os.environ.get('USERIO_API_TOKEN','')
        if not token:raise ValueError('existing Telegram mirror credential unavailable')
        url=os.environ.get('USERIO_TELEGRAM_QR_URL','http://127.0.0.1:18095').rstrip('/')+'/reconcile'
        # The native offset is exclusive: the newest record below native_id+1 is
        # the requested one when the provider still has it. A wider page would
        # miss an old message and turn a live id into a false negative.
        request=urllib.request.Request(url,data=canonical({'account_id':self.account_ref,
            'peer_id':peer_id,'limit':1,'before_id':min(native_id+1,2147483647),'scan':True}),
            headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with self.opener(request,timeout=30) as response:
            raw=response.read(65537)
        if len(raw)>65536:raise ValueError('Telegram page receipt exceeds limit')
        page=json.loads(raw)
        if (page.get('account_id'),page.get('peer_id'))!=(self.account_ref,peer_id):
            raise ValueError('Telegram page scope conflict')
        if page.get('provider_read_acknowledged') is not False:
            raise ValueError('invalid fresh Telegram receipt')
        ids=page.get('message_ids')
        if not isinstance(ids,list) or any(type(i) is not int or not 0<i<2**31 for i in ids):
            raise ValueError('invalid fresh Telegram receipt')
        fetched=page.get('fetched');oldest=page.get('oldest_id')
        if not (native_id in ids or (type(fetched) is int and fetched>0 and oldest==native_id)):
            raise ValueError('provider_source_not_live')
        api=Messenger(self.service._store,self.service,
            UserPrincipal(self.authorized_user,'mirror-reader','user',read_only=True))
        conv=api._conversation(self.account_ref,conversation_id)
        if str(conv.get('peer_id'))!=peer_id:raise ValueError('Telegram projection scope conflict')
        message=self._stored_message(conv,peer_id,provider_message_id)
        return self._validated_projection(api._project(conv,message),peer_id,conversation_id)

    def _stored_message(self, conv, peer_id, provider_message_id):
        if conv.get('account_ref')!=self.account_ref or str(conv.get('peer_id'))!=peer_id:
            raise ValueError('Telegram projection scope conflict')
        legacy=peer_id+':'+provider_message_id
        for mid in (self.account_ref+'|'+legacy,legacy):
            message=self.service._store.message(mid,source='telegram',user_id=self.authorized_user)
            if message:
                if message['conversation_id']!=conv['id']:break
                return message
        raise ValueError('fresh Telegram projection missing')

    def _validated_projection(self, projected, peer_id, conversation_id):
        """The same shape the relay provider publishes, with the same refusal codes."""
        if not isinstance(projected,dict):raise ValueError('actual provider source missing')
        s=projected.get('source') or {};a=projected.get('author') or {}
        if (s.get('account_ref'),s.get('peer_id'),s.get('conversation_id'))!=(self.account_ref,peer_id,conversation_id):
            raise ValueError('provider projection scope conflict')
        raw_id=s.get('provider_message_id')
        if (not isinstance(raw_id,str) or not raw_id.isdigit()
                or s.get('message_id') not in {self.account_ref+'|'+peer_id+':'+raw_id,peer_id+':'+raw_id}
                or s.get('direction') not in {'incoming','outgoing'}
                or not isinstance(projected.get('text'),str)
                or type(projected.get('at')) not in (int,float) or projected['at']<=0):
            raise ValueError('invalid provider projection origin')
        if not a.get('id'):raise ValueError('provider_author_unavailable')
        return projected

    def media(self, projected, *, attachment_index=0):
        """Return one stored Telegram message's native media through its owned bridge."""
        source=projected.get('source') or {}
        if (source.get('account_ref')!=self.account_ref
                or not source.get('conversation_id') or not source.get('message_id')):
            raise ValueError('Telegram media source scope conflict')
        selected=next((item for item in projected.get('media') or []
                       if item.get('attachment_index')==attachment_index),None)
        if selected is None:
            raise ValueError('invalid_attachment_index')
        from .adapters import TelegramChannelAdapter
        from .mcp_files import max_mcp_file_bytes
        file=TelegramChannelAdapter(self.service._store,self.service,self.authorized_user).download(
            file_ref=str(source['message_id']),attachment_index=attachment_index,
            max_bytes=max_mcp_file_bytes(store=self.service._store))
        return {'kind':'file','status':'ready','filename':file.filename,
                'mimeType':file.content_type,'bytes':len(file.data),
                'sha256':hashlib.sha256(file.data).hexdigest(),
                'dataBase64':base64.b64encode(file.data).decode(),'partial':False}

    def import_projection(self, projected, *, peer_id, conversation_id, kind='unknown'):
        # Reconciliation already ingested these rows using the selected client.
        source=projected['source']
        if (source['account_ref'],source['peer_id'],source['conversation_id'])!=(self.account_ref,peer_id,conversation_id):
            raise ValueError('Telegram projection scope conflict')

    def execute(self, envelope):
        action=envelope.get('action')
        registry = getattr(self, 'file_registry', None)
        if action == 'file' and registry is not None:
            selected = registry.select(self.authorized_user, self.account_ref, 'file')
            return selected.execute_local(envelope)
        return self.execute_local(envelope)

    def capabilities(self):
        return list(self.operations)

    def supports_mutation_readback(self, envelope):
        outbox = getattr(self.service, 'telegram_outbox', None)
        action = envelope.get('action')
        if action == 'telegram_admin':
            return self._supports_admin_readback(envelope)
        if action == 'react':
            support = getattr(outbox, 'supports_reaction_readback', None)
            return callable(getattr(outbox, 'read_reaction', None)) and (
                not callable(support) or support() is True)
        # Formatted replies/edits need native entity proof as well as a body
        # hash. The existing direct path already checks entities; its recovery
        # records do not yet retain them.
        return ('format' not in envelope.get('payload', {}) and
                ((action == 'reply' and callable(getattr(outbox, 'send_attempt', None))) or
                 (action == 'edit' and callable(getattr(outbox, 'reconcile_history', None)))))

    def readback_mutation(self, envelope, receipt=None):
        """Use the exact native reply attempt or native message edge, never
        text-only history matching. The normal direct path has already read
        the native message; a lost transport ACK must recover independently.
        """
        if envelope.get('action')=='telegram_admin':
            return self._readback_admin_mutation(envelope,receipt)
        if ((envelope.get('account_ref'), envelope.get('user_id')) !=
                (self.account_ref, self.authorized_user)
                or not self.supports_mutation_readback(envelope)):
            return None
        peer = str(envelope['peer_id'])
        source = str(envelope['source_provider_message_id'])
        action = envelope['action']
        thread = str(envelope.get('thread_id') or '')
        if not source.isdigit() or not 0 < int(source) <= 0x7fffffff:
            return None

        if action == 'react':
            emoji = envelope['payload']['emoji']
            if receipt is not None and (not isinstance(receipt, dict)
                    or receipt.get('account_ref') != self.account_ref
                    or str(receipt.get('peer_id')) != peer
                    or str(receipt.get('provider_message_id')) != source):
                return None
            proof = receipt.get('receipt') if isinstance(receipt, dict) else None

            def valid(proof):
                return (isinstance(proof, dict) and proof.get('ok') is True
                        and proof.get('account_id') == self.account_ref
                        and str(proof.get('peer_id')) == peer
                        and str(proof.get('message_id')) == source
                        and proof.get('provider_readback_verified') is True
                        and proof.get('own_reactions') == ([emoji] if emoji else []))

            if not valid(proof):
                proof = self.service.telegram_outbox.read_reaction(
                    account_ref=self.account_ref, peer_id=peer, message_id=source, emoji=emoji)
            if not valid(proof):
                return None
            return {'account_ref': self.account_ref, 'peer_id': peer,
                    'provider_message_id': source, 'receipt': proof}

        text = envelope['payload']['text']
        def valid_date(value):
            return type(value) in (float, int) and math.isfinite(value) and value > 0

        if receipt is not None:
            # execute_local only constructs these receipts after exact native
            # GET proof (including owned out flag, text, reply/thread or edit).
            if (not isinstance(receipt, dict) or receipt.get('account_ref') != self.account_ref
                    or str(receipt.get('peer_id')) != peer):
                return None
            native = str(receipt.get('provider_message_id') or '')
            if action == 'edit':
                return receipt if native == source else None
            if (native.isdigit() and 0 < int(native) <= 0x7fffffff
                    and receipt.get('text') == text and valid_date(receipt.get('provider_at'))
                    and str(receipt.get('reply_to_provider_message_id')) == source
                    and str(receipt.get('provider_thread_id') or '') == thread):
                return receipt
            return None

        body_hash = hashlib.sha256(text.encode('utf-8')).hexdigest()
        outbox = self.service.telegram_outbox
        if action == 'reply':
            proof = outbox.send_attempt(envelope['action_id'])
            if (not isinstance(proof, dict) or proof.get('state') != 'sent'
                    or proof.get('attempt_id') != envelope['action_id']
                    or proof.get('account_id') != self.account_ref
                    or str(proof.get('peer_id')) != peer or proof.get('kind') != 'reply'
                    or str(proof.get('reply_to_id')) != source
                    or str(proof.get('thread_id') or '') != thread
                    or proof.get('body_sha256') != body_hash
                    or not valid_date(proof.get('date'))):
                return None
            native = str(proof.get('message_id') or '')
            if not native.isdigit() or not 0 < int(native) <= 0x7fffffff:
                return None
            return {'account_ref': self.account_ref, 'peer_id': peer,
                    'provider_message_id': native,
                    'receipt': f"telegram-qr-reply:{proof.get('slot','?')}:{native}:{envelope['action_id']}",
                    'text': text, 'provider_at': float(proof['date']),
                    'reply_to_provider_message_id': source, 'provider_thread_id': thread}

        if int(source) == 0x7fffffff:
            return None  # The exclusive history cursor cannot exceed MTProto's range.
        proof = outbox.reconcile_history(account_ref=self.account_ref, peer_id=peer,
                                         limit=1, before_id=int(source)+1)
        if (not isinstance(proof, dict) or proof.get('account_id') != self.account_ref
                or str(proof.get('peer_id')) != peer
                or proof.get('provider_read_acknowledged') is not False
                or proof.get('message_ids') != [int(source)]):
            return None
        rows = proof.get('message_evidence')
        if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
            return None
        row = rows[0]
        if (row.get('message_id') != int(source) or row.get('body_sha256') != body_hash
                or row.get('outgoing') is not True or row.get('edited') is not True
                or not valid_date(row.get('date'))):
            return None
        return {'account_ref': self.account_ref, 'peer_id': peer,
                'provider_message_id': source, 'receipt': f'telegram-qr-edit:readback:{source}'}

    def execute_local(self, envelope):
        action=envelope.get('action')
        if (envelope.get('account_ref'), envelope.get('user_id')) != (
                self.account_ref, self.authorized_user) or action not in {'react','edit','reply','file','typing','button_click'}:
            raise DeliveryNotSubmittedError('Telegram account operation conflict')
        conversation = self.service._store.conversation(
            envelope['conversation_id'], user_id=self.authorized_user)
        if (conversation is None or conversation.get('account_ref') != self.account_ref
                or str(conversation.get('peer_id')) != str(envelope.get('peer_id'))):
            raise DeliveryNotSubmittedError('Telegram conversation changed')
        outbox = getattr(self.service, 'telegram_outbox', None)
        messenger=Messenger(self.service._store,self.service,
            UserPrincipal(self.authorized_user,'telegram-messenger-action','user'))
        projected, source_hash=messenger._binding(conversation,envelope['source_message_id'])
        if source_hash != envelope['source_hash']:
            raise DeliveryNotSubmittedError('Telegram source changed before provider action')
        if action=='file':
            send_file=getattr(outbox,'send_file',None)
            if not callable(send_file):
                raise DeliveryNotSubmittedError('Telegram file upload route unavailable')
            from .messenger_uploads import MessengerUploads
            metadata=envelope['payload']
            data=MessengerUploads(self.service._store,self.authorized_user).data(envelope)
            result=send_file(account_ref=self.account_ref,chat_id=str(envelope['peer_id']),
                filename=str(metadata['filename']),mime_type=str(metadata['mime_type']),
                caption=str(metadata.get('caption') or ''),data=data,
                sha256=str(metadata['sha256']),request_id=str(envelope['action_id']),
                force_document=metadata.get('force_document',False))
            if (not isinstance(result,dict) or result.get('ok') is not True
                    or result.get('account_id')!=self.account_ref
                    or str(result.get('peer_id'))!=str(envelope['peer_id'])
                    or not str(result.get('message_id') or '').isdigit()
                    or not 0<int(result.get('message_id') or '0')<=0x7FFFFFFF
                    or result.get('size')!=len(data)
                    or result.get('sha256')!=metadata['sha256']
                    or type(result.get('date')) not in (int,float) or result['date']<=0):
                raise RuntimeError('Telegram file upload receipt identity conflict')
            return {'account_ref':self.account_ref,'peer_id':str(envelope['peer_id']),
                'provider_message_id':str(result['message_id']),
                'receipt':f"telegram-qr-file:{result.get('slot','?')}:{result['message_id']}:{envelope['action_id']}",
                'filename':metadata['filename'],'mime_type':metadata['mime_type'],
                'size':len(data),'sha256':metadata['sha256'],'provider_at':float(result['date'])}
        if action=='typing':
            typing = getattr(outbox, 'typing', None)
            if not callable(typing):
                raise DeliveryNotSubmittedError('Telegram typing route unavailable')
            result = typing(account_ref=self.account_ref, peer_id=str(envelope['peer_id']),
                active=envelope['payload']['active'], thread_id=str(envelope.get('thread_id') or ''))
            if (not isinstance(result,dict) or result.get('ok') is not True
                    or result.get('account_id')!=self.account_ref
                    or str(result.get('peer_id'))!=str(envelope['peer_id'])
                    or result.get('active') is not envelope['payload']['active']
                    or str(result.get('thread_id') or '')!=str(envelope.get('thread_id') or '')
                    or result.get('provider_read_acknowledged') is not False):
                raise RuntimeError('Telegram typing receipt identity conflict')
            return {'account_ref':self.account_ref,'peer_id':str(envelope['peer_id']),
                    'receipt':result}
        if action=='react':
            send = getattr(outbox, 'react', None)
            if not callable(send):
                raise DeliveryNotSubmittedError('Telegram reaction route unavailable')
            result = send(chat=str(conversation.get('sender') or ''),
                chat_id=str(envelope['peer_id']), account_ref=self.account_ref,
                message_id=str(envelope['source_provider_message_id']),
                emoji=str(envelope['payload']['emoji']))
            if (not isinstance(result,dict) or result.get('ok') is not True
                    or result.get('account_id')!=self.account_ref
                    or str(result.get('peer_id'))!=str(envelope['peer_id'])
                    or str(result.get('message_id'))!=str(envelope['source_provider_message_id'])
                    or result.get('removed') is not (envelope['payload']['emoji']=='')):
                raise RuntimeError('Telegram reaction receipt identity conflict')
            return {'account_ref':self.account_ref, 'peer_id':str(envelope['peer_id']),
                'provider_message_id':str(envelope['source_provider_message_id']),
                'receipt':result}

        if action=='button_click':
            click=getattr(outbox,'button_click',None)
            if not callable(click):
                raise DeliveryNotSubmittedError('Telegram button route unavailable')
            p=envelope['payload']
            result=click(account_ref=self.account_ref,peer_id=str(envelope['peer_id']),
                message_id=str(envelope['source_provider_message_id']),row=p['row'],column=p['column'],
                button_text=p['button_text'],callback_data_base64=p['callback_data_base64'],
                request_id=str(envelope['action_id']))
            if (not isinstance(result,dict) or result.get('ok') is not True
                    or result.get('account_id')!=self.account_ref
                    or str(result.get('peer_id'))!=str(envelope['peer_id'])
                    or str(result.get('message_id'))!=str(envelope['source_provider_message_id'])
                    or result.get('button_text')!=p['button_text']
                    or result.get('row')!=p['row'] or result.get('column')!=p['column']
                    or result.get('status')!='accepted' or not result.get('provider_receipt')):
                raise RuntimeError('Telegram button receipt identity conflict')
            return {'account_ref':self.account_ref,'peer_id':str(envelope['peer_id']),
                'provider_message_id':str(envelope['source_provider_message_id']),
                'receipt':result['provider_receipt'],'button_text':p['button_text'],
                'row':p['row'],'column':p['column'],'callback_answer':result.get('callback_answer')}

        if action=='edit':
            if projected['source']['direction']!='outgoing' or projected['text']!=envelope['payload']['expected_text']:
                raise DeliveryNotSubmittedError('Telegram edit source is no longer the owned current message')
            edit=getattr(outbox,'edit_message',None)
            if not callable(edit):
                raise DeliveryNotSubmittedError('Telegram edit route unavailable')
            result=edit(chat_id=str(envelope['peer_id']),account_ref=self.account_ref,
                message_id=str(envelope['source_message_id']),expected_text=str(envelope['payload']['expected_text']),
                text=str(envelope['payload']['text']),
                **({'format': envelope['payload']['format']} if 'format' in envelope['payload'] else {}))
            if (not isinstance(result,dict) or result.get('ok') is not True
                    or result.get('account_id')!=self.account_ref
                    or str(result.get('peer_id'))!=str(envelope['peer_id'])
                    or str(result.get('message_id'))!=str(envelope['source_provider_message_id'])
                    or (result.get('input_text') != envelope['payload']['text'] or result.get('formatting_verified') is not True
                        if 'format' in envelope['payload'] else result.get('text') != envelope['payload']['text'])
                    or not isinstance(result.get('text'), str) or result.get('out') is not True):
                raise RuntimeError('Telegram edit readback identity conflict')

            current=self.service._store.message(envelope['source_message_id'],source='telegram',
                                                user_id=self.authorized_user)
            if current is None or current['conversation_id']!=conversation['id']:
                raise RuntimeError('Telegram edited message mirror row disappeared')
            row, _ = self.service.receive(InboxMessage(
                source='telegram', message_id=str(envelope['peer_id'])+':'+str(envelope['source_provider_message_id']),
                sender=str(current['sender']), sender_name=str(current.get('sender_name') or ''),
                body=str(result['text']), received_at=float(current['received_at']), direction='outgoing',
                peer_id=str(envelope['peer_id']), conversation_kind=str(conversation.get('conversation_kind') or 'unknown'),
                edited_at=float(result['edit_date']), attachments=tuple(current.get('attachments') or ()),
                reconciliation=True), route_id=str(conversation['route_id']), user_id=self.authorized_user,
                account_ref=self.account_ref)
            if row!=conversation['id']:
                raise RuntimeError('Telegram edit changed the conversation identity')
            return {'account_ref':self.account_ref,'peer_id':str(envelope['peer_id']),
                'provider_message_id':str(envelope['source_provider_message_id']),
                'receipt':f"telegram-qr-edit:{result.get('slot','?')}:{envelope['source_provider_message_id']}"}

        reply=getattr(outbox,'reply_message',None)
        if not callable(reply):
            raise DeliveryNotSubmittedError('Telegram reply route unavailable')
        result=reply(chat_id=str(envelope['peer_id']),account_ref=self.account_ref,
            message_id=str(envelope['source_provider_message_id']),
            thread_id=str(envelope.get('thread_id') or ''),expected_text=projected['text'],
            text=str(envelope['payload']['text']),request_id=str(envelope['action_id']),
            **({'format': envelope['payload']['format']} if 'format' in envelope['payload'] else {}))
        if (not isinstance(result,dict) or result.get('ok') is not True
                or result.get('account_id')!=self.account_ref
                or str(result.get('peer_id'))!=str(envelope['peer_id'])
                or not str(result.get('message_id') or '').isdigit()
                or not 0<int(result.get('message_id') or '0')<=0x7FFFFFFF
                or str(result.get('reply_to_id'))!=str(envelope['source_provider_message_id'])
                or str(result.get('thread_id') or '')!=str(envelope.get('thread_id') or '')
                or (result.get('input_text') != envelope['payload']['text'] or result.get('formatting_verified') is not True
                    if 'format' in envelope['payload'] else result.get('text') != envelope['payload']['text'])
                or not isinstance(result.get('text'), str) or result.get('out') is not True
                or type(result.get('date')) not in (int,float) or result['date']<=0):
            raise RuntimeError('Telegram reply receipt identity conflict')
        return {'account_ref':self.account_ref,'peer_id':str(envelope['peer_id']),
            'provider_message_id':str(result['message_id']),
            'receipt':f"telegram-qr-reply:{result.get('slot','?')}:{result['message_id']}:{envelope['action_id']}",
            'text':str(result['text']),'provider_at':float(result['date']),
            'reply_to_provider_message_id':str(result['reply_to_id']),
            'provider_thread_id':str(result.get('thread_id') or '')}

    def project_receipt(self,envelope,result):
        if envelope.get('action')=='telegram_admin':
            if envelope.get('operation') not in {'group_create','channel_create'}: return
            peer_id=str(result.get('peer_id') or '')
            detail=result.get('result') or {}
            kind=str(detail.get('conversation_kind') or ('group' if envelope['operation']=='group_create' else 'channel'))
            if not peer_id or kind not in {'group','channel'}: raise ValueError('Telegram created peer type is invalid')
            self.service._store.create_conversation('telegram',str(detail.get('title') or envelope['payload'].get('title') or peer_id),
                user_id=self.authorized_user,account_ref=self.account_ref,peer_id=peer_id,
                conversation_kind=kind,route_id='telegram')
            return
        if envelope.get('action')!='reply': return
        conversation=self.service._store.conversation(
            envelope['conversation_id'],user_id=self.authorized_user)
        if (conversation is None or conversation.get('account_ref')!=self.account_ref
                or str(conversation.get('peer_id'))!=str(envelope.get('peer_id'))):
            raise ValueError('Telegram reply receipt conversation changed')
        message=InboxMessage(
            source='telegram',message_id=str(envelope['peer_id'])+':'+str(result['provider_message_id']),
            sender=str(conversation.get('sender') or ''),
            sender_name=str(conversation.get('display_name') or ''),body=str(result['text']),
            received_at=float(result['provider_at']),direction='outgoing',
            peer_id=str(envelope['peer_id']),
            conversation_kind=str(conversation.get('conversation_kind') or 'unknown'),
            reconciliation=True,provider_reply_to=str(result['reply_to_provider_message_id']),
            provider_thread_id=str(result.get('provider_thread_id') or ''))
        row,_=self.service.receive(message,route_id=str(conversation['route_id']),
            user_id=self.authorized_user,account_ref=self.account_ref)
        if row!=conversation['id']:
            raise ValueError('Telegram reply receipt changed the conversation identity')
