"""Generic mail operations on the existing inbox mirror and Himalaya SMTP."""
import math
import re
import time
from email.utils import parseaddr

from .contracts import InboxMessage
from .delivery_receipt import read_receipt
from .gmail_sent_reconciliation import reconcile_original_gmail_sent
from .messenger import Messenger


def mail_id(value):
    return isinstance(value, str) and 0 < len(value) <= 512 and not re.search(r'[\s<>\x00-\x1f]', value)


def mail_address(value):
    return isinstance(value, str) and parseaddr(value)[1] == value and bool(re.fullmatch(r'[^\s@<>]+@[^\s@<>]+', value))


# REMOVE_AFTER 2027-02-14: retire the Python Gmail messenger provider after the Rust account
# connector serves the same owned mirror, native receipt reconciliation and reply contract.
class GmailMessengerProvider:
    operations = frozenset({'reply'})  # Inbox history is the maintained mirror, not live IMAP refresh.

    def __init__(self, service, account, user_id):
        self.service, self.authorized_user = service, user_id
        self.account_ref = account['id']
        self.alias = account['credential_ref'].removeprefix('himalaya:')
        self.source = 'gmail' if self.alias == 'gmail' else 'gmail:'+self.alias
        self.sender_id = parseaddr(account['display_name'])[1]
        if not mail_address(self.sender_id):raise ValueError('configured mailbox address required')

    def conversation(self, value):
        if (value['source'] != self.source or
                value['account_ref'] not in {self.account_ref, self.alias}):
            raise KeyError('conversation_not_found')
        peer = value.get('peer_id') or value['sender']
        if not mail_address(peer):raise ValueError('actual_mail_author_required')
        return dict(value, account_ref=self.account_ref, peer_id=peer)

    def resolve(self, peer_id, provider_message_id):
        if not mail_address(peer_id) or not mail_id(provider_message_id):raise ValueError('exact_mail_source_required')
        store = self.service._store
        message = store.message(provider_message_id, source=self.source, user_id=self.authorized_user)
        if not message:raise KeyError('message_not_found')
        conv = self.conversation(store.conversation(message['conversation_id'], user_id=self.authorized_user))
        if conv['peer_id'] != peer_id:raise ValueError('mail_peer_conflict')
        return conv['id']

    def _reply_scope(self, envelope):
        return (envelope.get('action') == 'reply'
            and envelope.get('user_id') == self.authorized_user
            and envelope.get('account_ref') == self.account_ref
            and envelope.get('channel') == 'gmail'
            and mail_address(envelope.get('peer_id'))
            and mail_id(envelope.get('source_provider_message_id'))
            and '@' in envelope['source_provider_message_id']
            and isinstance(envelope.get('action_id'), str)
            and bool(re.fullmatch(r'action_[0-9a-f]{64}', envelope['action_id'])))

    def _bound_reply(self, envelope):
        if not self._reply_scope(envelope):
            raise ValueError('mail_source_snapshot_conflict')
        api = Messenger(self.service._store, self.service, self.service._store.user(self.authorized_user))
        conv = api._conversation(self.account_ref, envelope['conversation_id'])
        projected, current = api._binding(conv, envelope['source_message_id'])
        if (current != envelope['source_hash'] or projected['binding'] != envelope['source_binding']
                or envelope['peer_id'] != conv['peer_id'] or envelope['account_ref'] != self.account_ref
                or envelope['channel'] != 'gmail'):
            raise ValueError('mail_source_snapshot_conflict')
        source_id = projected['source']['provider_message_id']
        if (not mail_id(source_id) or '@' not in source_id
                or source_id != envelope['source_provider_message_id']):
            raise ValueError('actual_rfc_message_id_required')
        subject = next((line.removeprefix('Тема: ').strip() for line in projected['text'].splitlines()
                        if line.startswith('Тема: ')), 'UserIO reply')
        subject = subject if subject.lower().startswith('re:') else 'Re: '+subject
        return source_id, subject[:998]

    def _receipt(self, envelope, receipt, observed_at):
        return {'account_ref':self.account_ref, 'peer_id':envelope['peer_id'], 'receipt':receipt,
            'provider_message_id':self.service.gmail_outbox.outgoing_message_id(self.alias, envelope['action_id']),
            'sent_copy':read_receipt(receipt).get('sent_copy') or {},
            'submitted_at':observed_at, 'delivery_status':'smtp_accepted'}

    def execute(self, envelope):
        if envelope['action'] != 'reply':raise ValueError('mail_operation_not_supported')
        if envelope['user_id'] != self.authorized_user:raise ValueError('mail_user_conflict')
        source_id, subject = self._bound_reply(envelope)
        outbox = self.service.gmail_outbox
        receipt = outbox.send_message(account=self.alias, sender=self.sender_id,
            recipient=envelope['peer_id'], message_id=source_id, body=envelope['payload']['text'],
            draft_id=envelope['action_id'], subject=subject)
        return self._receipt(envelope, receipt, time.time())

    def supports_mutation_readback(self, envelope):
        outbox = self.service.gmail_outbox
        return bool(self._reply_scope(envelope) and outbox is not None
            and getattr(outbox, '_binary', None) and getattr(outbox, '_config', None)
            and callable(getattr(outbox, '_runner', None))
            and callable(getattr(outbox, 'outgoing_message_id', None)))

    def authoritative_mutation_ack(self, envelope, receipt):
        # A local, durable, identity-bound successful SMTP command is acceptance
        # even if the subsequent Sent append failed. It is not recipient delivery.
        outbox = self.service.gmail_outbox
        if (not self._reply_scope(envelope) or not isinstance(receipt, dict)
                or not callable(getattr(outbox, 'outgoing_message_id', None))):
            return False
        mid = outbox.outgoing_message_id(self.alias, envelope['action_id'])
        prefix = f"himalaya:{self.alias}:{envelope['action_id']}:{mid}:"
        valid_receipts = {prefix + state for state in
            ('saved', 'not_saved_command_failed', 'not_saved_rejected')}
        raw = receipt.get('receipt')
        stamp = receipt.get('submitted_at')
        if (not isinstance(raw, str) or raw not in valid_receipts
                or receipt.get('account_ref') != self.account_ref
                or receipt.get('peer_id') != envelope['peer_id']
                or receipt.get('provider_message_id') != mid
                or receipt.get('delivery_status') != 'smtp_accepted'
                or type(stamp) not in (int, float) or not math.isfinite(stamp) or stamp <= 0):
            return False
        return receipt.get('sent_copy') == read_receipt(raw)['sent_copy']

    def readback_mutation(self, envelope, receipt):
        # A missing or unreadable Sent copy says nothing about SMTP submission;
        # never retransmit the message based on its absence.
        if not self.supports_mutation_readback(envelope):
            return None
        try:
            source_id, subject = self._bound_reply(envelope)
        except (ValueError, KeyError, TypeError):
            return None
        found = reconcile_original_gmail_sent(
            self.service.gmail_outbox, account=self.alias, sender=self.sender_id,
            recipient=envelope['peer_id'], draft_id=envelope['action_id'],
            body=envelope['payload']['text'], expected_subject=subject,
            expected_reply_to=source_id)
        if found is None:
            return None
        # If the direct ACK was lost, its original timestamp is not known.
        # This is the time of positive receipt observation, not delivery time.
        observed_at = receipt['submitted_at'] if self.authoritative_mutation_ack(envelope, receipt) else time.time()
        return self._receipt(envelope, found, observed_at)

    def project_receipt(self, envelope, result):
        # An accepted outgoing mirror is reconciliation; it never becomes AI input.
        self.service.receive(InboxMessage(source=self.source, message_id=result['provider_message_id'],sender=envelope['peer_id'],
            body=envelope['payload']['text'], received_at=result['submitted_at'], direction='outgoing',
            reconciliation=True, peer_id=envelope['peer_id'], conversation_kind='direct',
            provider_reply_to=envelope['source_provider_message_id'], provider_thread_id=envelope['thread_id']),
            route_id='gmail-read-only', user_id=self.authorized_user, account_ref=self.account_ref)
