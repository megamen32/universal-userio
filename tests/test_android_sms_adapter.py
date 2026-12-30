from __future__ import annotations

from account_bindings import enroll
from universal_userio.adapters import UnifiedChannels
from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, **_kwargs: object) -> str:
        return "draft"


class Outbox:
    def send_reply(self, **_kwargs: object) -> str:
        return "unexpected"


class Gateway:
    def __init__(self) -> None:
        self.sent: list[tuple[str, str]] = []

    def inbound(self) -> list[InboxMessage]:
        return [InboxMessage("sms", "sms-1", "+15551234567", "Need help", 1_700_000_000.0)]

    def send(self, *, to: str, body: str, idempotency_key: str) -> str:
        assert idempotency_key
        self.sent.append((to, body))
        return "android-accepted-1"


def test_android_sms_syncs_to_userio_and_approved_draft_uses_gateway(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite")
    gateway = Gateway()
    service = UserIOService(
        store, Generator(), Outbox(), sms_gateway=gateway,
        sms_user_id=store.default_user_id, sms_route_id="sms",
    )
    enroll(store, "sms", "sms", credential_ref="sms-native:default")  # the default device's explicit account binding
    # An explicitly enrolled native account receives system-store history
    # through ingress; its adapter list must not poll the notification queue.
    service.receive(InboxMessage("sms", "sms-1", "+15551234567", "Need help", 1_700_000_000.0),
                    route_id="sms", user_id=store.default_user_id, account_ref="sms")
    def unexpected_poll():
        raise AssertionError("native ingress must not be re-polled by the stored adapter")
    gateway.inbound = unexpected_poll
    channels = UnifiedChannels(store, service, store.default_user_id)

    chats = channels.adapter("sms").list()
    assert len(chats) == 1
    assert chats[0]["channel"] == "sms"
    assert chats[0]["last_message_snippet"] == "Need help"

    draft = service.prepare_manual_message(chats[0]["id"],body="We can help.",request_id="sms-adapter-fixture-0001",notify=False)
    approved = service.approve(draft.id, user_id=store.default_user_id)
    assert approved.status == "approved"
    assert gateway.sent == [("+15551234567", "We can help.")]


def _locked_service(tmp_path, *, manual: bool):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite")
    gateway = Gateway()
    service = UserIOService(
        store, Generator(), Outbox(), sms_gateway=gateway,
        sms_user_id=store.default_user_id, sms_route_id="sms",
        sms_manual_approve=manual,
    )
    enroll(store, "sms", "sms", credential_ref="sms-native:default")  # the default device's explicit account binding
    store.register_identity(
        source="sms", external_id="+15551234567", identity_id="person_sms", display_name="SMS Peer"
    )
    store.set_rule(identity_id="person_sms", source="sms", route_id="sms", mode="auto_send")
    return store, gateway, service


def test_sms_manual_approve_lock_blocks_auto_send_until_explicit_approve(tmp_path) -> None:
    store, gateway, service = _locked_service(tmp_path, manual=True)

    message = InboxMessage("sms", "sms-auto-1", "+15551234567", "Need help", 1_700_000_000.0)
    _, accepted, draft = service.receive_and_plan(message, route_id="sms")

    assert accepted is True
    assert draft is not None and draft.status == "proposed"
    assert gateway.sent == []

    approved = service.approve(draft.id, user_id=store.default_user_id)
    assert approved.status == "approved"
    assert approved.receipt == "android-accepted-1"
    assert gateway.sent == [("+15551234567", "draft")]


def test_sms_auto_send_still_works_without_the_manual_lock(tmp_path) -> None:
    store, gateway, service = _locked_service(tmp_path, manual=False)

    message = InboxMessage("sms", "sms-auto-2", "+15551234567", "Need help", 1_700_000_000.0)
    _, accepted, draft = service.receive_and_plan(message, route_id="sms")

    assert accepted is True
    assert draft is not None and draft.status == "approved"
    assert gateway.sent == [("+15551234567", "draft")]


def test_legacy_default_sms_migrated_account_approves_once_and_reads_back(tmp_path):
    from universal_userio.provider_readback import original_provider_receipt

    native_id = '12345678-1234-4234-8234-123456789abc'

    class ReadbackGateway(Gateway):
        def __init__(self):
            super().__init__()
            self.reads = []

        def send(self, **kwargs):
            super().send(**kwargs)
            return native_id

        def original_send_status(self, **kwargs):
            self.reads.append(kwargs)
            return {'id': native_id, 'status': 'sent', 'evidence': 'android_sms_sent_callback'}

    path = tmp_path / 'old.sqlite'
    gateway = ReadbackGateway()
    store = SQLiteUserIOStore(path)
    owner = store.default_user_id
    enroll(store, 'sms', 'sms', credential_ref='sms-native:default')
    service = UserIOService(store, Generator(), Outbox(), sms_gateway=gateway, sms_user_id=owner)
    chat, _ = service.receive(InboxMessage('sms', 'fixture-before-restart', '+15550000001', 'fixture', 1),
                              route_id='sms', user_id=owner)
    assert store.conversation(chat, user_id=owner)['account_ref'] == ''
    draft = service.prepare_manual_message(chat, body='fixture reply', request_id='fixture-restart-001',
                                           user_id=owner, notify=False)
    store.close()

    store = SQLiteUserIOStore(path)
    service = UserIOService(store, Generator(), Outbox(), sms_gateway=gateway, sms_user_id=owner)
    conversation = store.conversation(chat, user_id=owner)
    assert conversation['account_ref'] == 'sms'
    approved = service.approve(draft.id, user_id=owner)
    assert approved.status == 'approved' and approved.receipt == native_id
    assert service.approve(draft.id, user_id=owner).replayed
    assert gateway.sent == [('+15550000001', 'fixture reply')]
    assert original_provider_receipt(service, approved, conversation, user_id=owner) == native_id
    assert gateway.reads == [dict(to='+15550000001', body='fixture reply',
                                   idempotency_key=draft.id, device_id='')]
    assert original_provider_receipt(service, approved, {**conversation, 'account_ref': 'sms:other'},
                                     user_id=owner) is None
    other, _ = store.create_user('fixture-other', 'fixture-password')
    assert original_provider_receipt(service, approved, conversation, user_id=other.user_id) is None
    assert original_provider_receipt(service, approved, {**conversation, 'peer_id': 'other-peer'},
                                     user_id=owner) is None
    import pytest
    from universal_userio.service import DeliveryUnavailableError
    wrong = service.prepare_manual_message(chat, body='wrong account fixture', request_id='fixture-wrong-account-001',
                                           user_id=owner, notify=False)
    with store._connection:
        store._connection.execute("UPDATE conversations SET account_ref='sms:other' WHERE user_id=? AND id=?",
                                  (owner, chat))
    with pytest.raises(DeliveryUnavailableError):
        service.approve(wrong.id, user_id=owner)
    assert store.draft(wrong.id, user_id=owner).status == 'proposed'
    assert store.delete_account('sms',user_id=owner)
    for ref in ('', 'sms'):
        assert original_provider_receipt(service, approved, {**conversation, 'account_ref': ref},
                                         user_id=owner) is None
    assert len(gateway.reads) == 1 and len(gateway.sent) == 1
    store.close()


def test_legacy_default_sms_wrong_binding_and_foreign_owner_refuse_before_io(tmp_path):
    import pytest
    from universal_userio.contracts import DeliveryNotSubmittedError
    from universal_userio.provider_readback import original_provider_receipt

    class ReadbackGateway(Gateway):
        def original_send_status(self, **kwargs):
            raise AssertionError('unbound default cannot query the device')

    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    owner = store.default_user_id
    other, _ = store.create_user('fixture-other', 'fixture-password')
    gateway = ReadbackGateway()
    service = UserIOService(store, Generator(), Outbox(), sms_gateway=gateway, sms_user_id=owner)
    for user, credential in [(owner, 'sms-agent:fixture-other-device'),
                             (other.user_id, 'sms-native:default')]:
        store.bind_channel_route(user_id=user, source='sms', route_id='sms')
        enroll(store, 'sms', 'sms', user_id=user, credential_ref=credential)
        chat, _ = service.receive(InboxMessage('sms', 'fixture-boundary', '+15550000002', 'fixture', 1),
                                  route_id='sms', user_id=user)
        draft = service.prepare_manual_message(chat, body='fixture reply', request_id='fixture-boundary-001',
                                               user_id=user, notify=False)
        for ref in ('', 'sms'):
            with store._connection:
                store._connection.execute("UPDATE conversations SET account_ref=? WHERE user_id=? AND id=?",
                                          (ref, user, chat))
            with pytest.raises(DeliveryNotSubmittedError):
                service.approve(draft.id, user_id=user)
            assert store.draft(draft.id, user_id=user).status == 'proposed'
            assert original_provider_receipt(service, draft, store.conversation(chat, user_id=user),
                                             user_id=user) is None
    assert gateway.sent == []
    store.close()
