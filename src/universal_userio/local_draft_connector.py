"""Compatibility entry point for local draft preparation."""


def prepare_local(self, conversation, draft, user_id, scheduled):
    """Reject unregistered local dispatch before it can create an effect."""
    from .service import DeliveryUnavailableError
    raise DeliveryUnavailableError('account connector binding is required')
