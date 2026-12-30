"""Bind each enrolled account once to the built-in connectors declared at startup.

The service declares, once, which built-in connector serves each provider.
An account is bound when it is enrolled (or found at startup) and unbound when
it is removed. Approval, messenger actions and history refresh only select
from these bindings; none of them constructs a connector for a request.
"""
import logging
import weakref

_LOG = logging.getLogger(__name__)


def _made(factory, *args):
    """A connector this account can be bound to now, or None when it cannot."""
    if factory is None:
        return None
    try:
        return factory(*args)
    except Exception as error:  # an unusable credential leaves the account unbound
        _LOG.warning('Account binding skipped: %s', type(error).__name__)
        return None


def bindings_for(tables, user_id, record):
    """The connectors one enrolled account gets, by kind."""
    provider, account_ref = record['provider'], record['id']
    made = {
        'reply': _made(tables['reply'].get(provider), user_id, account_ref),
        'outbox': _made(tables['outbox'].get(provider), user_id, account_ref),
        'messenger': _made(tables['messenger'].get(provider), user_id, account_ref, record, None),
        'history': _made(tables['history'].get(provider), user_id, account_ref, record),
    }
    return {kind: connector for kind, connector in made.items() if connector is not None}


def bind_account(service, user_id, account_ref):
    """(Re)bind one enrolled account; an absent account loses its bindings."""
    registry = service.connector_registry
    record = next((item for item in service._store.accounts(user_id=user_id)
                   if item['id'] == account_ref), None)
    key = (user_id, account_ref)
    if record is None:
        registry.bindings.pop(key, None)
        return
    made = bindings_for(service.account_binding_tables, user_id, record)
    legacy = legacy_history(service, user_id, record)
    if legacy is not None:
        made['legacy_history'] = legacy
    registry.bindings[key] = made


def legacy_history(service, user_id, record):
    """History of an application-bound messenger provider that pages natively."""
    provider = getattr(service, 'messenger_providers', {}).get(record['id'])
    if (provider is None or not record['enabled'] or 'read' not in record['capabilities']
            or getattr(provider, 'authorized_user', user_id) != user_id
            or not callable(getattr(provider, 'history', None))
            or not callable(getattr(provider, 'import_projection', None))):
        return None
    from .legacy_history_connector import LegacyHistoryConnector
    return LegacyHistoryConnector(service._store, provider, user_id, record['id'])


def bind_existing(service):
    """Bind every account already enrolled when the service starts."""
    keys = getattr(service._store, 'account_keys', None)
    for user_id, account_ref in (keys() if keys else ()):
        bind_account(service, user_id, account_ref)


def follow_enrollment(service):
    """Bind each account at enrollment, for as long as the service lives."""
    owner = weakref.ref(service)

    def changed(user_id, account_ref):
        live = owner()
        if live is not None:
            bind_account(live, user_id, account_ref)
        return live is not None

    add = getattr(service._store, 'add_account_listener', None)
    if add is not None:
        add(changed)


def declare_outbox_provider(service, provider):
    """Declare that this provider's accounts deliver through the configured outbox."""
    outbox = service.connector_registry.route_outbox
    service.account_binding_tables['outbox'][provider] = lambda user_id, account_ref: outbox
    bind_existing(service)


def bind_messenger(service, account_ref, provider):
    """Bind an application-configured messenger provider to one account.

    The account's history binding follows the provider it now has.
    """
    service.messenger_providers[account_ref] = provider
    keys = getattr(service._store, 'account_keys', None)
    for user_id, ref in (keys() if keys else ()):
        if ref == account_ref:
            bind_account(service, user_id, ref)
