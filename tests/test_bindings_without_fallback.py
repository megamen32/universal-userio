import pytest


def test_local_prepare_refuses_without_registered_account():
    from universal_userio.local_draft_connector import prepare_local

    with pytest.raises(Exception, match='account connector binding is required'):
        prepare_local(object(), object(), 'user', object(), False)


def test_dated_connector_fallback_markers_are_gone():
    from pathlib import Path

    root = Path(__file__).parents[1] / 'src' / 'universal_userio'
    text = ''.join(path.read_text() for path in (
        root / 'connector_draft.py', root / 'connector_contract.py',
        root / 'local_draft_connector.py'))
    assert 'REMOVE_AFTER 2027-01-10' not in text
    assert 'REMOVE_AFTER 2027-01-17' not in text


def test_enrolled_account_is_bound_once_and_unbound_on_removal(tmp_path):
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path / 'bindings.sqlite3')
    try:
        service = UserIOService(store, object(), object())
        registry, owner = service.connector_registry, store.default_user_id
        assert registry.bound(owner, 'max:fixture', 'reply') is None
        store.register_account(account_id='max:fixture', provider='max', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='connector:fixture')
        bound = registry.bound(owner, 'max:fixture', 'reply')
        assert bound is not None and registry.bound(owner, 'max:fixture', 'reply') is bound
        # A service started later binds the same enrolled account at startup.
        assert UserIOService(store, object(), object()).connector_registry.bound(
            owner, 'max:fixture', 'reply') is not None
        store.delete_account('max:fixture')
        assert registry.bound(owner, 'max:fixture', 'reply') is None
    finally:
        store.close()


def test_unenrolled_account_conversation_is_refused_not_sent(tmp_path):
    import pytest
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import DeliveryUnavailableError, UserIOService
    from universal_userio.store import SQLiteUserIOStore

    class Outbox:
        calls = []

        def send_reply(self, **kwargs):
            self.calls.append(kwargs)
            return 'sent'

    class Generator:
        def suggest(self, **_kwargs):
            return 'draft'

    store = SQLiteUserIOStore(tmp_path / 'refused.sqlite3')
    try:
        outbox = Outbox()
        service = UserIOService(store, Generator(), object(), telegram_outbox=outbox)
        message = InboxMessage('telegram', 'telegram:1|2:3', 'peer', 'hello', 1.0, peer_id='2')
        cid, _ = service.receive(message, route_id='telegram', account_ref='telegram:1')
        draft = service.propose(cid, message)
        with pytest.raises(DeliveryUnavailableError, match='account connector binding is required'):
            service.approve(draft.id)
        assert outbox.calls == []
    finally:
        store.close()


def test_route_only_pending_rows_do_not_use_a_global_outbox(tmp_path):
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    class Outbox:
        def __init__(self):
            self.calls = []

        def send_reply(self, **kwargs):
            self.calls.append(kwargs)
            return 'sent'

    class WhatsApp:
        def __init__(self):
            self.calls = []

        def send(self, **kwargs):
            self.calls.append(kwargs)
            return 'sent'

    class Generator:
        def suggest(self, **_kwargs):
            return 'draft'

    store = SQLiteUserIOStore(tmp_path / 'route-only.sqlite3')
    outbox, whatsapp = Outbox(), WhatsApp()
    try:
        service = UserIOService(store, Generator(), outbox,
                                telegram_outbox=outbox, whatsapp_outbox=whatsapp)
        for source in ('sms', 'chatgpt', 'whatsapp', 'max', 'matrix', 'telegram'):
            message = InboxMessage(source, f'{source}:message', 'peer', 'hello', 1.0,
                                   peer_id='peer')
            conversation_id, _ = service.receive(message, route_id=source, account_ref='')
            draft = service.prepare_manual_message(
                conversation_id, body='reply', request_id=f'pending-{source}-0001', notify=False,
            )
            with pytest.raises(Exception, match='binding|required|unavailable'):
                service.approve(draft.id)
        assert outbox.calls == []
        assert whatsapp.calls == []
    finally:
        store.close()

def test_old_shape_store_keeps_user_accounts_across_http_reply_boundary(tmp_path, monkeypatch):
    """Origin/main's old rows still route replies only through each user's account."""
    import json
    from pathlib import Path
    import subprocess
    import sys
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    root = Path(__file__).parents[1]
    origin = tmp_path / 'origin'
    origin.mkdir()
    archive = subprocess.run(
        ['git', 'archive', 'd82945fd6aaa33622f0ea0e189ce49a1bb3b60ac', 'src/universal_userio', 'src/userio_adapter_sdk'],
        cwd=root, check=True, stdout=subprocess.PIPE,
    ).stdout
    subprocess.run(['tar', '-x', '-C', str(origin)], input=archive, check=True)
    database = tmp_path / 'old.sqlite3'
    writer = r'''
import json
import sys
sys.path.insert(0, sys.argv[2])
from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
store = SQLiteUserIOStore(sys.argv[1])
users = []
for name in ('user_a', 'user_b'):
    user, _ = store.create_user(name, 'fixture-password')
    users.append(user.user_id)
    for provider in ('sms', 'chatgpt'):
        store.register_account(
            account_id=f'{provider}:{name}', provider=provider, display_name=name,
            can_read=True, can_reply=True, credential_ref='fixture',
            user_id=user.user_id,
        )
        store.bind_channel_route(user_id=user.user_id, source=provider, route_id=provider)
service = UserIOService(store, None, None)
for user_id, name in zip(users, ('user_a', 'user_b')):
    for provider in ('sms', 'chatgpt'):
        service.receive(
            InboxMessage(provider, f'{provider}:message', f'{name}-peer', 'hello', 1,
                        peer_id=f'{name}-peer'),
            route_id=provider, user_id=user_id, account_ref='',
        )
print(json.dumps(users))
store.close()
'''
    result = subprocess.run(
        [sys.executable, '-c', writer, str(database), str(origin / 'src')],
        check=True, capture_output=True, text=True,
    )
    users = json.loads(result.stdout)
    calls = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            body = json.dumps({'version': 1, 'capabilities': ['reply']}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            length = int(self.headers['Content-Length'])
            request = json.loads(self.rfile.read(length))
            calls.append(request)
            target = request['input']
            body = json.dumps({
                'version': 1, 'request_id': request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'message_ref': f"receipt-{len(calls)}",
                           'peer_ref': target['peer_ref']},
            }).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        url = f'http://127.0.0.1:{server.server_port}'
        token_file = tmp_path / 'connector-token'
        token_file.write_text('fixture-token')
        monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([
            {'user_id': user_id, 'account_ref': f'{provider}:{name}',
             'url': url, 'token_file': str(token_file)}
            for user_id, name in zip(users, ('user_a', 'user_b'))
            for provider in ('sms', 'chatgpt')
        ]))
        from universal_userio.service import UserIOService
        from universal_userio.store import SQLiteUserIOStore

        store = SQLiteUserIOStore(database)
        service = UserIOService(store, None, None)
        rows = store._connection.execute(
            'SELECT user_id,source,account_ref,id FROM conversations ORDER BY user_id,source'
        ).fetchall()
        assert sorted((row['user_id'], row['source'], row['account_ref']) for row in rows) == sorted([
            (users[0], 'chatgpt', 'chatgpt:user_a'),
            (users[0], 'sms', 'sms:user_a'),
            (users[1], 'chatgpt', 'chatgpt:user_b'),
            (users[1], 'sms', 'sms:user_b'),
        ])
        rows_a = [row for row in rows if row['user_id'] == users[0]]
        for row in rows_a:
            draft = service.prepare_manual_message(
                row['id'], body='reply', request_id=f'old-data-{row["source"]}-0001',
                user_id=users[0], notify=False,
            )
            assert service.approve(draft.id, user_id=users[0]).status == 'approved'
            assert service.approve(draft.id, user_id=users[0]).replayed
        assert [call['account_ref'] for call in calls] == [
            'chatgpt:user_a', 'sms:user_a',
        ]
        assert all(call['account_ref'] != 'chatgpt:user_b' for call in calls)
        store.register_account(
            account_id='sms:second', provider='sms', display_name='second',
            can_read=True, can_reply=True, credential_ref='fixture', user_id=users[0],
        )
        ambiguous = store.create_conversation(
            'sms', 'ambiguous-peer', user_id=users[0], route_id='sms',
        )
        draft = service.prepare_manual_message(
            ambiguous['id'], body='reply', request_id='old-data-ambiguous-0001',
            user_id=users[0], notify=False,
        )
        with pytest.raises(Exception, match='sms_account_binding_required|account'):
            service.approve(draft.id, user_id=users[0])
        assert len(calls) == 2
        store.close()
    finally:
        server.shutdown()
        thread.join(timeout=5)
        server.server_close()


def test_bound_media_preserves_selected_connector_and_pre_submit_size_guard(monkeypatch):
    from types import SimpleNamespace
    import base64

    from universal_userio import connector_draft, draft_formatting
    from universal_userio.connector_contract import ConnectorError

    owner, account = 'fixture-owner', 'fixture-account'
    data = b'fixture'
    identity = 'fixture-attachment'
    metadata = {'filename': 'fixture.txt', 'mime_type': 'text/plain', 'size': len(data),
                'sha256': 'fixture-digest', 'upload_id': 'fixture-upload'}

    class Store:
        def accounts(self, *, user_id):
            assert user_id == owner
            return [{'id': account, 'enabled': True, 'capabilities': ['reply']}]

        def draft_reply_anchor(self, draft_id, *, user_id):
            assert user_id == owner
            return None

        def draft_delivery_state(self, draft_id, *, user_id):
            assert user_id == owner
            return {'generation': 1, 'schedule_date': None}

        def draft_attachment_snapshot(self, draft_id, *, user_id):
            assert user_id == owner
            return [(identity, metadata, data)]

        def draft_media_ids(self, draft_id, *, user_id):
            assert user_id == owner
            return [metadata['upload_id']]

    connector = SimpleNamespace(capabilities=lambda: ['reply', 'media_send', 'media_inline'])

    class Registry:
        read_evaluator = None

        def __init__(self):
            self.sent = []

        def has_account(self, user_id, account_ref):
            assert (user_id, account_ref) == (owner, account)
            return False

        def bound(self, user_id, account_ref, operation):
            assert (user_id, account_ref, operation) == (owner, account, 'reply')
            return connector

        def execute(self, user_id, account_ref, operation, target, *, request_id, connector):
            assert (user_id, account_ref, operation) == (owner, account, 'media_send')
            self.sent.append((connector, target))
            return {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': 'fixture-receipt'}

    registry = Registry()
    service = SimpleNamespace(_store=Store(), connector_registry=registry)
    draft = SimpleNamespace(id='fixture-draft', conversation_id='fixture-chat', body='fixture')
    conversation = {'account_ref': account, 'source': 'synthetic', 'peer_id': 'fixture-peer'}
    expected = {'expected_attachments': [identity]}
    monkeypatch.setattr(draft_formatting, 'load', lambda *args, **kwargs: [])
    monkeypatch.setattr(connector_draft, 'INLINE_BYTES', len(data) - 1)
    with pytest.raises(ValueError, match='attachments_too_large'):
        connector_draft.prepare(service, draft, conversation, owner, expected)
    assert registry.sent == []

    monkeypatch.setattr(connector_draft, 'INLINE_BYTES', len(data))
    send = connector_draft.prepare(service, draft, conversation, owner, expected)
    assert registry.sent == []
    assert send() == 'fixture-receipt'
    [(selected, target)] = registry.sent
    assert selected is connector
    assert base64.b64decode(target['attachments'][0]['data_base64']) == data

    connector.capabilities = lambda: ['reply']
    with pytest.raises(ConnectorError, match='unsupported_operation'):
        connector_draft.prepare(service, draft, conversation, owner, expected)
    assert len(registry.sent) == 1


def test_other_owner_persisted_and_late_telegram_bindings_deliver_only_exact_account(tmp_path):
    """Both old review findings: all owners at startup and enrollment, no fallback."""
    from account_bindings import enroll
    from universal_userio.contracts import InboxMessage
    from universal_userio.service import DeliveryUnavailableError, UserIOService
    from universal_userio.store import SQLiteUserIOStore

    class FakeTelegram:
        def __init__(self):
            self.calls = []

        def send_reply(self, **kwargs):
            self.calls.append(kwargs)
            return f"fixture-receipt-{len(self.calls)}"

    class Generator:
        def suggest(self, **_kwargs):
            return "fixture reply"

    class NoFallback:
        def send_reply(self, **_kwargs):
            raise AssertionError("an enrolled Telegram draft must not use a route fallback")

    path = tmp_path / "other-owner-bindings.sqlite3"
    accounts = ("telegram:fixture-startup", "telegram:fixture-late")
    store = SQLiteUserIOStore(path)
    other, _ = store.create_user("other-binding-fixture", "synthetic-password")
    other_id = other.user_id
    store.bind_channel_route(user_id=other_id, source="telegram", route_id="telegram")
    enroll(store, accounts[0], "telegram", user_id=other_id)
    store.close()

    store = SQLiteUserIOStore(path)
    telegram = FakeTelegram()
    try:
        service = UserIOService(store, Generator(), NoFallback(), telegram_outbox=telegram)
        registry = service.connector_registry
        default_owner = store.default_user_id
        assert default_owner != other_id
        initial = registry.bound(other_id, accounts[0], "outbox")
        assert initial is not None
        assert registry.bound(default_owner, accounts[0], "outbox") is None
        assert registry.bound(other_id, accounts[1], "outbox") is None
        enroll(store, accounts[1], "telegram", user_id=other_id)
        assert registry.bound(other_id, accounts[1], "outbox") is not None
        assert registry.bound(default_owner, accounts[1], "outbox") is None

        conversations = []
        expected = []
        for index, account in enumerate(accounts, start=1):
            bound = registry.bound(other_id, account, "outbox")
            peer = str(100 + index)
            message = InboxMessage(
                "telegram", f"{account}|{peer}:1", peer, "fixture", 1.0, peer_id=peer,
            )
            conversation_id, accepted = service.receive(
                message, route_id="telegram", user_id=other_id, account_ref=account,
            )
            assert accepted
            conversations.append(conversation_id)
            draft = service.prepare_manual_message(
                conversation_id, body=f"fixture reply {index}",
                request_id=f"fixture-other-owner-{index}", user_id=other_id, notify=False,
            )
            result = service.approve(draft.id, user_id=other_id)
            assert result.status == "approved"
            assert service.approve(draft.id, user_id=other_id).replayed
            assert registry.bound(other_id, account, "outbox") is bound
            expected.append((account, peer, f"fixture reply {index}", draft.id))
        assert [
            (call["account_ref"], call["chat_id"], call["body"], call["draft_id"])
            for call in telegram.calls
        ] == expected
        assert registry.bound(other_id, accounts[0], "outbox") is initial

        assert store.delete_account(accounts[1], user_id=other_id)
        assert registry.bound(other_id, accounts[1], "outbox") is None
        assert registry.bound(other_id, accounts[0], "outbox") is initial
        draft = service.prepare_manual_message(
            conversations[1], body="removed fixture account",
            request_id="fixture-other-owner-removed", user_id=other_id, notify=False,
        )
        with pytest.raises(DeliveryUnavailableError, match="account connector binding is required"):
            service.approve(draft.id, user_id=other_id)
        assert store.draft(draft.id, user_id=other_id).status == "proposed"
        assert len(telegram.calls) == 2
    finally:
        store.close()
