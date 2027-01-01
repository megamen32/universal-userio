"""Built-in account adapters and their optional post-acceptance mirrors."""
import logging
import time

from .contracts import InboxMessage

_LOG = logging.getLogger(__name__)


def configure(self, store, max_user_id, max_client):
    from .connector_contract import ConnectorRegistry
    from .adapters import MatrixChannelAdapter, WhatsAppChannelAdapter, MaxChannelAdapter
    from .stored_connector import StoredConnector
    from .matrix_connector import MatrixStoredConnector
    from .whatsapp_connector import WhatsAppReplyConnector
    from .max_connector import MaxReplyConnector
    from .dion_history_connector import DionHistoryConnector
    from .vk_history_connector import VKHistoryConnector
    from .vk_reply_connector import VKReplyConnector
    from .yandex_reply_connector import YandexReplyConnector
    from .gmail_reply_connector import GmailReplyConnector
    from .chatgpt_reply_connector import ChatGPTReplyConnector
    from .sms_reply_connector import SMSReplyConnector
    from .dion_reply_connector import DionReplyConnector
    factories = {
        'matrix': lambda user, account: StoredConnector(store, self, user, account, 'matrix', MatrixChannelAdapter),
        'matrix-reply': lambda user, account: MatrixStoredConnector(store, self, user, account, 'matrix', MatrixChannelAdapter),
        'whatsapp': lambda user, account: StoredConnector(store, self, user, account, 'whatsapp', WhatsAppChannelAdapter),
        'whatsapp-reply': lambda user, account: WhatsAppReplyConnector(store, self, user, account, 'whatsapp', WhatsAppChannelAdapter),
        'max-reply': lambda user, account: MaxReplyConnector(store, self, user, account, 'max', MaxChannelAdapter),
        'dion-history': lambda user, account: DionHistoryConnector(store, self, user, account),
        'vk-history': lambda user, account: VKHistoryConnector(store, self, user, account),
        'vk-reply': lambda user, account: VKReplyConnector(store, self, user, account),
        'yandex-reply': lambda user, account: YandexReplyConnector(store, self, user, account),
        'gmail-reply': lambda user, account: GmailReplyConnector(store, self, user, account),
        'chatgpt-reply': lambda user, account: ChatGPTReplyConnector(store, self, user, account),
        'sms-reply': lambda user, account: SMSReplyConnector(store, self, user, account),
        'dion-reply': lambda user, account: DionReplyConnector(store, self, user, account),
    }
    self.connector_registry = ConnectorRegistry.from_environment(factories)
    from .account_links import link_connector
    from .assigned_accounts import connector as assigned_connector
    self.connector_registry.linked = lambda user, account: link_connector(store, user, account) or assigned_connector(store, user, account)
    # Search helpers and Messenger receive this same store, including scoped
    # HTTP/MCP paths. Reuse the registry's one startup-selected pure evaluator;
    # no per-request environment lookup and no new DB field.
    store._core_read_evaluator = self.connector_registry.read_evaluator
    from .vk_web import VKWeb
    from .max_web import MaxWeb
    self.connector_registry.draft_upload_factories = {'vk': VKWeb, 'max': MaxWeb}
    self.draft_upload_factories = self.connector_registry.draft_upload_factories
    self.connector_registry.http_file_send_policies = {
        'dion': lambda user, ref, conversation: 'messenger',
        'telegram': lambda user, ref, conversation: 'messenger' if ref and any(
            a['id'] == ref and a['provider'] == 'telegram' for a in store.accounts(user_id=user)) else None,
    }
    from .messenger_vk import VKMessengerProvider
    from .messenger_dion import DionMessengerProvider
    def max_messenger(user, ref):
        from .messenger_max import PersonalMaxMessengerProvider
        return PersonalMaxMessengerProvider(self, ref, user)

    def telegram_messenger(user, ref, record, injected):
        if injected is not None or not record['enabled'] or not str(record['credential_ref']).startswith('telegram-qr:'):
            return injected
        from .messenger_telegram_mirror import TelegramMirrorProvider
        provider = TelegramMirrorProvider(self, ref, user)
        provider.file_registry = ConnectorRegistry({(user, ref): [provider]})
        return provider

    self.connector_registry.local_messenger_factories = {
        'telegram': telegram_messenger,
        'max': lambda user, ref, record, injected: max_messenger(user, ref)
            if record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
        'vk': lambda user, ref, record, injected: injected or VKMessengerProvider(self, ref, user)
            if ref.startswith('vk:') and record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
        'dion': lambda user, ref, record, injected: injected or DionMessengerProvider(self, ref, user)
            if record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
    }
    self.connector_registry.local_history_factories = {
        'dion': lambda user, account, record: factories['dion-history'](user, account)
            if str(record['credential_ref']).startswith('connector:') else None,
        'max': lambda user, account, record: factories['max-reply'](user, account)
            if (str(record.get('credential_ref') or '').startswith('connector:')
                or account == 'max' and user == max_user_id and max_client is not None) else None,
        'vk': lambda user, account, record: factories['vk-history'](user, account)
            if account.startswith('vk:') and str(record.get('credential_ref') or '').startswith('connector:') else None,
        'telegram': lambda user, account, record: self._relay_history_binding(user, account),
    }
    from .http_media_adapters import LocalMedia, RAW, METADATA
    self.connector_registry.local_media_factories = {
        name: (lambda user, account, name=name: LocalMedia(self, user, RAW[name], METADATA[name],
            metadata_without_attachments=name == 'telegram', registered_metadata=name != 'telegram'))
        for name in RAW
    }
    # Declared once: the built-in connector each provider's enrolled accounts
    # are bound to (account_binding binds them at startup and enrollment).
    from .local_draft_connector import OutboxReplyConnector
    outbox = OutboxReplyConnector(self)
    self.connector_registry.route_outbox = outbox
    self.account_binding_tables = {
        'reply': {'max': factories['max-reply'], 'matrix': factories['matrix-reply'],
                  'vk': factories['vk-reply'], 'yandex': factories['yandex-reply'],
                  'gmail': factories['gmail-reply'], 'chatgpt': factories['chatgpt-reply'],
                  'sms': lambda user, account: SMSReplyConnector(store, self, user, account,
                                                                 legacy=account == 'sms'),
                  'dion': factories['dion-reply']},
        'outbox': {'telegram': lambda user, account: outbox, 'whatsapp': lambda user, account: outbox},
        'messenger': self.connector_registry.local_messenger_factories,
        'history': self.connector_registry.local_history_factories,
    }


def mirror_receipt(self, approved, receipt, user_id):
    # Persist acceptance first. A read-side outage must not invalidate a
    # real receipt or cause another outbound write. MAX's listener can be
    # delayed, so hydrate this exact sent message before the web refresh.
    conversation = self._store.conversation(approved.conversation_id, user_id=user_id)
    if conversation and conversation['source']=='yandex':
        try:
            from .yandex.web import YandexWeb
            YandexWeb(self,user_id).archive_receipt(conversation,receipt)
        except Exception as error:
            _LOG.warning('Accepted Yandex receipt mirror is pending: %s',type(error).__name__)
    if conversation and conversation['source']=='vk' and str(conversation.get('account_ref') or '').startswith('vk:'):
        try:
            from .account_connections import reconcile_vk_receipt
            reconcile_vk_receipt(self,conversation,receipt,user_id=user_id)
        except Exception as error:
            _LOG.warning('Accepted VK receipt mirror is pending: %s',type(error).__name__)
    if conversation and conversation['source']=='dion' and str(conversation.get('account_ref') or '').startswith('dion:'):
        try:
            from .dion_chat import reconcile_dion_receipt
            reconcile_dion_receipt(self,conversation,receipt,user_id=user_id)
        except Exception as error:
            _LOG.warning('Accepted DION receipt mirror is pending: %s',type(error).__name__)
    if conversation and (str(conversation["source"]) == "gmail"
                         or str(conversation["source"]).startswith("gmail:")):
        try:
            # The letter the mail transport accepted belongs in its own
            # chat. Without this mirror the conversation shows nothing,
            # so the owner cannot see what was sent.
            from .delivery_receipt import read_receipt
            message_id = str(read_receipt(receipt).get("message_id") or "")
            if message_id:
                peer = str(conversation.get("peer_id") or conversation.get("sender") or "")
                self.receive(InboxMessage(source=str(conversation["source"]),
                    message_id=message_id, sender=peer, body=approved.body,
                    received_at=time.time(), direction="outgoing",
                    reconciliation=True, peer_id=peer, conversation_kind="direct"),
                    route_id=str(conversation["route_id"]), user_id=user_id,
                    account_ref=str(conversation.get("account_ref") or ""))
        except Exception as error:
            _LOG.warning('Accepted Gmail receipt mirror is pending: %s',type(error).__name__)
    if conversation and conversation["source"] == "max":
        try:
            from .max_ingress import message_envelope, _own_id
            from .adapters import inbox_message_from_envelope
            client=self.max_client_for(conversation,user_id)
            peer = str(conversation.get("peer_id") or conversation["sender"])
            row = client.get_message(chat_id=peer, message_id=receipt)
            if str(row.get("id")) != str(receipt) or str(row.get("sender")) != _own_id(client):
                raise ValueError("MAX receipt read did not match the sent message")
            envelope = message_envelope(row, chat_id=peer, own_id=_own_id(client),
                kind=str(conversation.get("conversation_kind") or "direct"),
                reconciliation=True, title=str(conversation.get("display_name") or ""))
            if envelope is not None:
                if str(conversation.get('account_ref') or '').startswith('max:'):
                    envelope['message_id']=str(conversation['account_ref'])+'|'+peer+':'+str(row['id'])
                self.receive(inbox_message_from_envelope(envelope, received_at=float(envelope["received_at"])),
                    route_id=str(conversation["route_id"]), user_id=user_id,
                    account_ref=str(conversation.get("account_ref") or "max"))
        except Exception as error:
            _LOG.warning("Accepted MAX receipt mirror is pending: %s", type(error).__name__)
