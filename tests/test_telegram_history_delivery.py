"""Receipt-first, exact provider-history fallback; never replay an uncertain send."""
import json
import hashlib
import io
import time
import urllib.error

import pytest

from test_telegram_delivery_reconciliation import (
    _JournalOutbox, _insert_provider_message, _make_due, _telegram_service, _uncertain_draft,
    RecordingOutbox,
)
from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker
from universal_userio.adapters import TelegramQrHttpOutbox


class HistoryOutbox(_JournalOutbox):
    def __init__(self, state='absent'):
        super().__init__({'state': state})
        self.page = {'account_id': 'telegram:540308572', 'peer_id': '-1003724214344',
                     'message_ids': [501], 'oldest_id': 501, 'has_more': False,
                     'provider_read_acknowledged': False, 'fetched': 1, 'mirrored': 1}
        self.requests = []

    def reconcile_history(self, **kwargs):
        self.requests.append(kwargs)
        page = dict(self.page)
        page['message_evidence'] = []
        for native_id in page['message_ids']:
            m = self.store.message('telegram:540308572|-1003724214344:' + str(native_id), source='telegram')
            if m:
                page['message_evidence'].append({'message_id': native_id, 'date': m['received_at'],
                    'outgoing': m['direction'] == 'outgoing',
                    'body_sha256': hashlib.sha256(m['body'].encode()).hexdigest(),
                    'edited': bool(m.get('edited_at')), 'has_reply_context': bool(m.get('provider_reply_to') or m.get('provider_thread_id')),
                    'has_attachments': any(a['kind'] not in ('telegram_routing', 'webpage') for a in m.get('attachments', []))})
        return page


def scenario(tmp_path, *, state='absent', direction='outgoing', body=None, age=1):
    outbox = HistoryOutbox(state)
    service, draft_id = _telegram_service(tmp_path, outbox)
    outbox.store = service._store
    with pytest.raises(RuntimeError):
        service.approve(draft_id)
    draft = service._store.draft(draft_id)
    claim = service._store.draft_delivery_state(draft_id)
    _insert_provider_message(service, draft_id, '501', claim['sending_at'] + age,
                             direction=direction, body=draft.body if body is None else body)
    _make_due(service, draft_id)
    return service, draft_id, outbox


def test_connector_chat_read_resolves_without_legacy_journal(tmp_path):
    """No QR outbox journal: the connector's fresh native readback alone decides."""
    from universal_userio.connector_contract import ConnectorRegistry

    class Connector:
        def capabilities(self):
            return ['channels.read']

        def execute(self, request):
            assert request['operation'] == 'channels.read'
            body = self.service._store.draft(self.draft_id).body
            claim = self.service._store.draft_delivery_state(self.draft_id)
            return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                    'result': {'chat': {'peer_id': '-1003724214344', 'messages': [{
                        'message_id': 'telegram:540308572|-1003724214344:501', 'body': body,
                        'received_at': claim['sending_at'] + 2.0, 'outgoing': True,
                        'has_attachments': False, 'edited': False,
                        'provider_reply_to': '', 'provider_thread_id': ''}]}}}

    from test_telegram_delivery_reconciliation import _telegram_service, _JournalOutbox
    service, draft_id = _telegram_service(tmp_path, _JournalOutbox({"state": "pending"}))
    try:
        service.approve(draft_id)
    except RuntimeError:
        pass
    assert service._store.draft(draft_id).status == "sending"
    # The account-scoped connector replaces the legacy journal entirely.
    service.telegram_outbox = object()
    connector = Connector()
    connector.service, connector.draft_id = service, draft_id
    service.connector_registry = ConnectorRegistry({(service._store.default_user_id, 'telegram:540308572'): [connector]})
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'delivered', result
    assert result['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'
    assert service._store.draft_delivery_state(draft_id)['status'] == 'approved'


def test_unreadable_legacy_journal_falls_back_to_connector_readback(tmp_path):
    from universal_userio.connector_contract import ConnectorRegistry

    class Connector:
        def capabilities(self):
            return ['channels.read']

        def execute(self, request):
            body = self.service._store.draft(self.draft_id).body
            claim = self.service._store.draft_delivery_state(self.draft_id)
            return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                    'result': {'chat': {'peer_id': '-1003724214344', 'messages': [{
                        'message_id': 'telegram:540308572|-1003724214344:501', 'body': body,
                        'received_at': claim['sending_at'] + 2.0, 'outgoing': True,
                        'has_attachments': False, 'edited': False,
                        'provider_reply_to': '', 'provider_thread_id': ''}]}}}

    class DeadJournalOutbox(_JournalOutbox):
        def send_attempt(self, attempt_id):
            raise RuntimeError('telegram-qr connector is unreachable')

    service, draft_id, outbox = scenario(tmp_path, state='absent')
    outbox.send_attempt = DeadJournalOutbox.send_attempt.__get__(outbox)
    connector = Connector()
    connector.service, connector.draft_id = service, draft_id
    service.connector_registry = ConnectorRegistry({(service._store.default_user_id, 'telegram:540308572'): [connector]})
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'delivered', result
    assert result['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'


def test_identical_body_competing_drafts_both_adopt_the_same_message(tmp_path):
    """Two uncertain sends of the identical text: the delivered message satisfies
    both claims; neither may retry after adoption."""
    from universal_userio.connector_contract import ConnectorRegistry

    class Connector:
        def __init__(self, service):
            self.service = service

        def capabilities(self):
            return ['channels.read']

        def execute(self, request):
            claim = self.service._store.draft_delivery_state(self.service.draft_id)
            body = self.service._store.draft(self.service.draft_id).body
            return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                    'result': {'chat': {'peer_id': '-1003724214344', 'messages': [{
                        'message_id': 'telegram:540308572|-1003724214344:501', 'body': body,
                        'received_at': claim['sending_at'] + 2.0, 'outgoing': True,
                        'has_attachments': False, 'edited': False,
                        'provider_reply_to': '', 'provider_thread_id': ''}]}}}

    service, draft_id, outbox = scenario(tmp_path, state='absent')
    user = service._store.default_user_id
    service._store._connection.execute(
        "INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) "
        "VALUES(?,?,?,?,?,?,?,?)",
        (user, 'draft_web_twin', service._store.draft(draft_id).conversation_id,
         service._store.draft(draft_id).body, 'sending', 0, 'claimed', 1))
    service._store._connection.commit()
    connector = Connector(service)
    connector.draft_id = draft_id
    service.connector_registry = ConnectorRegistry({(user, 'telegram:540308572'): [connector]})
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'delivered', result
    assert result['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'


@pytest.mark.parametrize('journal_state', ['absent', 'pending', 'unknown'])
def test_background_closes_exact_fresh_outgoing_history_match_without_resending(tmp_path, journal_state):
    service, draft_id, outbox = scenario(tmp_path, state=journal_state)
    assert TelegramDeliveryReconciliationWorker(service).run_once() == 1
    state = service._store.draft_delivery_state(draft_id)
    assert state['status'] == 'approved'
    assert state['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'
    assert state['next_check_at'] is None
    assert state['evidence']['history']['matched_message_id'].endswith(':501')
    assert len(outbox.sent) == 1
    assert outbox.requests


def test_connector_chat_read_provides_history_evidence(tmp_path):
    from universal_userio.connector_contract import ConnectorRegistry

    class Connector:
        def capabilities(self):
            return ['channels.read']

        def execute(self, request):
            assert request['operation'] == 'channels.read'
            body = self.service._store.draft(self.draft_id).body
            claim = self.service._store.draft_delivery_state(self.draft_id)
            return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                    'result': {'chat': {'peer_id': '-1003724214344', 'messages': [{
                        'message_id': 'telegram:540308572|-1003724214344:501', 'body': body,
                        'received_at': claim['sending_at'] + 2.0, 'outgoing': True,
                        'has_attachments': False, 'edited': False,
                        'provider_reply_to': '', 'provider_thread_id': ''}]}}}

    service, draft_id, outbox = scenario(tmp_path)
    service._store._connection.execute("DELETE FROM messages WHERE message_id LIKE '%:501'")
    service._store._connection.commit()
    connector = Connector()
    connector.service, connector.draft_id = service, draft_id
    service.connector_registry = ConnectorRegistry({(service._store.default_user_id, 'telegram:540308572'): [connector]})
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'delivered', result
    assert result['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'
    assert service._store.draft_delivery_state(draft_id)['status'] == 'approved'


def test_identical_body_competing_drafts_both_adopt_the_same_message(tmp_path):
    """Two uncertain sends of the identical text: the delivered message satisfies
    both claims; neither may retry after adoption."""
    from universal_userio.connector_contract import ConnectorRegistry

    class Connector:
        def capabilities(self):
            return ['channels.read']

        def execute(self, request):
            claim = self.service._store.draft_delivery_state(self.service.draft_id)
            body = self.service._store.draft(self.service.draft_id).body
            return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                    'result': {'chat': {'peer_id': '-1003724214344', 'messages': [{
                        'message_id': 'telegram:540308572|-1003724214344:501', 'body': body,
                        'received_at': claim['sending_at'] + 2.0, 'outgoing': True,
                        'has_attachments': False, 'edited': False,
                        'provider_reply_to': '', 'provider_thread_id': ''}]}}}

    service, draft_id, outbox = scenario(tmp_path, state='absent')
    user = service._store.default_user_id
    service._store._connection.execute(
        "INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) "
        "VALUES(?,?,?,?,?,?,?,?)",
        (user, 'draft_web_twin', service._store.draft(draft_id).conversation_id,
         service._store.draft(draft_id).body, 'sending', 0, 'claimed', 1))
    service._store._connection.commit()
    connector = Connector()
    connector.service, connector.draft_id = service, draft_id
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'delivered', result
    assert result['receipt'] == 'telegram-history:telegram:540308572|-1003724214344:501'


def test_complete_scan_absence_releases_the_claim_for_retry(tmp_path):
    service, draft_id, outbox = scenario(tmp_path, body='другой текст')
    result = service.reconcile_draft_delivery(draft_id, provider_history=True)
    assert result['resolution'] == 'not_submitted', result
    assert result['retry_allowed'] is True
    state = service._store.draft_delivery_state(draft_id)
    assert state['status'] == 'proposed'
    assert state['delivery_state'] == 'not_submitted'


def test_connector_history_page_shapes_registry_chat_read():
    import hashlib

    from universal_userio.telegram_delivery_history import connector_history_page

    chat = {'peer_id': '99', 'messages': [{
        'message_id': 'telegram:540308572|99:7', 'body': 'привет', 'received_at': 123.0,
        'outgoing': True, 'has_attachments': False, 'edited': False,
        'provider_reply_to': '', 'provider_thread_id': ''}]}
    page = connector_history_page(chat, 'telegram:540308572', '99')
    assert page['account_id'] == 'telegram:540308572' and page['peer_id'] == '99'
    assert page['message_ids'] == [7] and page['oldest_id'] == 7 and page['has_more'] is False
    evidence = page['message_evidence'][0]
    assert evidence['message_id'] == 7 and evidence['outgoing'] is True
    assert evidence['body_sha256'] == hashlib.sha256('привет'.encode()).hexdigest()
    assert evidence['date'] == 123.0 and evidence['edited'] is False
    assert evidence['has_attachments'] is False and evidence['has_reply_context'] is False


@pytest.mark.parametrize('change', ['incoming', 'wrong_text', 'old', 'future', 'wrong_account',
                                    'wrong_peer', 'stale_local_only', 'attachment', 'duplicate', 'reply_context'])
def test_history_requires_exact_scoped_outgoing_payload(tmp_path, change):
    """Exact-payload discipline: candidates failing predicates stay uncertain;
    a complete scan with no exact-text candidate proves non-submission."""
    complete_scan_absence = change in {'wrong_text', 'old', 'future', 'stale_local_only'}
    service, draft_id, outbox = scenario(
        tmp_path, direction='incoming' if change == 'incoming' else 'outgoing',
        body='другой ответ' if change == 'wrong_text' else None,
        age=-7200 if change == 'old' else 172800 if change == 'future' else 1)
    if change == 'wrong_account':
        outbox.page['account_id'] = 'telegram:someone_else'
    if change == 'wrong_peer':
        outbox.page['peer_id'] = '123456'
    if change == 'stale_local_only':
        outbox.page['message_ids'] = []
    if change == 'attachment':
        service._store._connection.execute(
            'INSERT INTO message_attachments (user_id,source,message_id,idx,kind,content_type,filename) VALUES (?,?,?,?,?,?,?)',
            (service._store.default_user_id, 'telegram', 'telegram:540308572|-1003724214344:501',
             0, 'document', 'application/pdf', 'unexpected.pdf'))
        service._store._connection.commit()
    if change == 'duplicate':
        draft = service._store.draft(draft_id)
        _insert_provider_message(service, draft_id, '502', time.time(), direction='outgoing', body=draft.body)
        outbox.page['message_ids'].append(502)
    if change == 'reply_context':
        service._store._connection.execute(
            "UPDATE messages SET provider_reply_to='different-message' WHERE message_id=?",
            ('telegram:540308572|-1003724214344:501',))
        service._store._connection.commit()
    TelegramDeliveryReconciliationWorker(service).run_once()
    state = service._store.draft_delivery_state(draft_id)
    if complete_scan_absence:
        assert state['status'] == 'proposed'
        assert state['delivery_state'] == 'not_submitted'
        return
    assert state['status'] in ('sending', 'delivery_unknown')
    assert not state['receipt']
    assert state['next_check_at'] is not None
    assert len(outbox.sent) == 1


def test_history_no_match_releases_and_explicit_retry_resends_once(tmp_path):
    service, draft_id, outbox = scenario(tmp_path, body='не совпало')
    TelegramDeliveryReconciliationWorker(service).run_once()
    state = service._store.draft_delivery_state(draft_id)
    assert state['status'] == 'proposed'
    assert state['evidence']['history']['reason'] == 'no_exact_match'
    # The explicit retry: the same draft is re-approved; the unknown journal
    # outcome leaves the new claim durably uncertain, but the resend happened.
    with pytest.raises(RuntimeError):
        service.approve(draft_id)
    assert len(outbox.sent) == 2


def test_history_paginates_with_saved_cursor_instead_of_repeating_latest_page(tmp_path):
    service, draft_id, outbox = scenario(tmp_path)
    outbox.page.update(message_ids=[900], oldest_id=900, has_more=True)
    _insert_provider_message(service, draft_id, '900', time.time() + 60)
    TelegramDeliveryReconciliationWorker(service).run_once()
    _make_due(service, draft_id)
    outbox.page.update(message_ids=[501], oldest_id=501, has_more=False)
    TelegramDeliveryReconciliationWorker(service).run_once()
    assert outbox.requests[-1]['before_id'] == 900
    assert service._store.draft(draft_id).status == 'approved'
    assert len(outbox.sent) == 1


def test_history_cannot_override_attempt_generation_or_expired_worker(tmp_path):
    service, draft_id, outbox = scenario(tmp_path)
    original = outbox.reconcile_history
    def stale(**kwargs):
        result = original(**kwargs)
        service._store._connection.execute('UPDATE drafts SET delivery_attempt_generation=delivery_attempt_generation+1 WHERE id=?', (draft_id,))
        service._store._connection.commit()
        return result
    outbox.reconcile_history = stale
    TelegramDeliveryReconciliationWorker(service).run_once()
    assert service._store.draft(draft_id).status == 'sending'
    assert len(outbox.sent) == 1


def test_provider_second_precision_does_not_hide_a_same_second_send(tmp_path):
    service, draft_id, outbox = scenario(tmp_path)
    claim = service._store.draft_delivery_state(draft_id)
    service._store._connection.execute('UPDATE messages SET received_at=? WHERE message_id=?',
        (int(claim['sending_at']), 'telegram:540308572|-1003724214344:501'))
    service._store._connection.commit()
    TelegramDeliveryReconciliationWorker(service).run_once()
    assert service._store.draft(draft_id).status == 'approved'
    assert len(outbox.sent) == 1


def test_history_adapter_preserves_pagination_and_checks_peer_identity():
    requests = []
    def runner(request, **kwargs):
        requests.append((json.loads(request.data), kwargs))
        return io.BytesIO(json.dumps({'account_id': 'telegram:1', 'peer_id': '999'}).encode())
    outbox = TelegramQrHttpOutbox('http://unused', 'protected', runner=runner)
    with pytest.raises(RuntimeError, match='identity mismatch'):
        outbox.reconcile_history(account_ref='telegram:1', peer_id='2', before_id=77)
    assert requests[0][0]['before_id'] == 77
    assert requests[0][1]['timeout'] == 20


def test_history_adapter_honors_429_without_leaking_response_text():
    def runner(request, **kwargs):
        raise urllib.error.HTTPError(request.full_url, 429, 'quota',
            {'Retry-After': '123'}, io.BytesIO(b'private provider response'))
    outbox = TelegramQrHttpOutbox('http://unused', 'protected', runner=runner)
    with pytest.raises(Exception) as error:
        outbox.reconcile_history(account_ref='telegram:1', peer_id='2')
    assert error.value.retry_after_seconds == 123
    assert 'private' not in str(error.value)


def test_stale_cached_text_is_never_accepted_instead_of_fresh_provider_payload(tmp_path):
    service, draft_id, outbox = scenario(tmp_path)
    original = outbox.reconcile_history
    def actual_provider_text_changed(**kwargs):
        page = original(**kwargs)
        page['message_evidence'][0]['body_sha256'] = hashlib.sha256(b'actual different text').hexdigest()
        return page
    outbox.reconcile_history = actual_provider_text_changed
    TelegramDeliveryReconciliationWorker(service).run_once()
    state = service._store.draft_delivery_state(draft_id)
    assert state['status'] == 'proposed'
    assert state['delivery_state'] == 'not_submitted'
    assert len(outbox.sent) == 1

def test_mtproto_recovered_source_bound_reply_preserves_exact_anchor(tmp_path):
    service, draft_id = _uncertain_draft(tmp_path, {
        "state":"sent", "kind":"reply", "slot":"account-1",
        "account_id":"telegram:540308572", "peer_id":"-1003724214344",
        "message_id":"450", "reply_to_id":"305", "thread_id":""})
    user_id=service._store.default_user_id
    draft=service._store.draft(draft_id)
    message_key="telegram:540308572|-1003724214344:305"
    original=service._store.message(message_key,source="telegram")
    with service._store._connection:
        service._store._connection.execute(
            "INSERT INTO draft_reply_origins "
            "(user_id,draft_id,conversation_id,account_ref,peer_id,message_key,provider_message_id,source_body_sha256) "
            "VALUES (?,?,?,?,?,?,?,?)",
            (user_id,draft_id,draft.conversation_id,"telegram:540308572","-1003724214344",
             message_key,"305",hashlib.sha256(original["body"].encode()).hexdigest()))
    result=service.reconcile_draft_delivery(draft_id)
    assert result["resolution"]=="delivered"
    assert result["receipt"] == f"telegram-qr:account-1:450:{draft_id}:reply_to:305:thread:"
    assert service._store.draft(draft_id).status=="approved"


def test_mtproto_reply_provider_id_alone_does_not_approve_without_bound_origin(tmp_path):
    service,draft_id=_uncertain_draft(tmp_path,{
        "state":"sent", "kind":"reply", "slot":"account-1",
        "account_id":"telegram:540308572", "peer_id":"-1003724214344",
        "message_id":"450", "reply_to_id":"305", "thread_id":""})
    result=service.reconcile_draft_delivery(draft_id)
    assert result["resolution"]=="unknown"
    assert result["reason"]=="reply_source_binding_missing"
    assert service._store.draft(draft_id).status=="sending"
