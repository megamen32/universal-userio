"""Trusted Matrix connector for account-owned offline message history."""

from .adapters import MatrixChannelAdapter
from .stored_connector import make_server as _make_server


def make_server(address, store, service, user_id, token):
    return _make_server(address, store, service, user_id, token,
                        provider='matrix', adapter=MatrixChannelAdapter)
