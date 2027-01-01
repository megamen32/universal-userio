"""Explicit account bindings for test fixtures.

Delivery never falls back to an unbound connector, so a fixture enrolls the
exact account its conversation names; enrollment binds the built-in connector.
"""


def enroll(store, account_ref, provider, *, user_id=None, credential_ref=None,
           can_read=True, can_reply=True):
    store.register_account(
        account_id=account_ref, provider=provider, display_name=account_ref,
        can_read=can_read, can_reply=can_reply,
        credential_ref=credential_ref or f'test-binding:{account_ref}', user_id=user_id)


def bind_outbox_provider(service, provider):
    """Declare a test provider whose accounts deliver through the service outbox."""
    from universal_userio.account_binding import declare_outbox_provider
    declare_outbox_provider(service, provider)


def bind_messenger(service, account_ref, provider):
    """Bind a fake messenger provider to an enrolled account, as the runtime does."""
    from universal_userio.account_binding import bind_messenger as bind
    bind(service, account_ref, provider)
