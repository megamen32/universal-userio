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
