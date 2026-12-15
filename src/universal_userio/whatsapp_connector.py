"""Trusted WhatsApp connector over the existing offline adapter."""

import os

from .adapters import WhatsAppChannelAdapter
from . import stored_connector


def execute(store, service, user_id, request):
    return stored_connector.execute(store, service, user_id, request,
                                    provider='whatsapp', adapter=WhatsAppChannelAdapter)


def make_server(address, store, service, user_id, token):
    return stored_connector.make_server(address, store, service, user_id, token,
                                        provider='whatsapp', adapter=WhatsAppChannelAdapter)


def main():
    from .service import UserIOService
    from .store import SQLiteUserIOStore

    path = os.environ.get('USERIO_DB_PATH', '')
    token = os.environ.get('USERIO_API_TOKEN', '')
    if not path or not os.path.isfile(path) or not token:
        raise ValueError('existing USERIO_DB_PATH and USERIO_API_TOKEN required')
    store = SQLiteUserIOStore(path)
    service = UserIOService(store, None, None)
    server = make_server(('127.0.0.1', int(os.environ.get('USERIO_WHATSAPP_CONNECTOR_PORT', '0'))),
                         store, service, store.owner().user_id, token)
    try:
        server.serve_forever()
    finally:
        server.server_close()


if __name__ == '__main__':
    main()
