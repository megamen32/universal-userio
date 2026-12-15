"""Source-bound connector downloads for the existing channels MCP surface."""
import base64
import binascii
import hashlib

from .contracts import ChannelFile
from .messenger import Messenger


def configured_download(store, service, principal, file_ref, attachment_index, max_bytes, *, http_media=False):
    registry = getattr(service, 'connector_registry', None)
    if registry is None or not registry.registrations:
        return None
    channel, separator, ref = file_ref.partition(':')
    if not separator or not ref:
        raise ValueError('invalid_file_ref')
    refs = (ref, channel + ':' + ref) if ref.startswith(channel + ':') else (channel + ':' + ref, ref)
    message = next((row for key in refs if (row := store.message(key, source=channel, user_id=principal.user_id))), None)
    if not message:
        if any(user == principal.user_id and ref.startswith(account + '|')
               for user, account in registry.registrations):
            raise KeyError('message_not_found')
        return None
    conversation = store.conversation(message['conversation_id'], user_id=principal.user_id)
    if not conversation:
        raise KeyError('conversation_not_found')
    account = conversation.get('account_ref') or ''
    if not registry.has_account(principal.user_id, account):
        return None
    if principal.messenger_grants is not None:
        from .scoped_permissions import grant_for
        if grant_for(principal, account, conversation['id']) is None:
            raise PermissionError('chat_or_account_outside_token_scope')
    messenger = Messenger(store, service, principal)
    result = (messenger._media(account, conversation['id'], message['message_id'], attachment_index, 99)
              if http_media else messenger.media(account, conversation['id'], message['message_id'], attachment_index))
    content = result['content']
    if not isinstance(content, dict) or content.get('kind') != 'file' or content.get('status') != 'ready' or content.get('partial') is not False:
        raise ValueError('invalid_connector_media')
    encoded = content.get('dataBase64')
    if not isinstance(encoded, str) or len(encoded) > 4 * ((max_bytes + 2) // 3):
        raise ValueError('invalid_connector_media')
    try:
        data = base64.b64decode(encoded, validate=True)
    except (ValueError, binascii.Error):
        raise ValueError('invalid_connector_media') from None
    if (len(data) > max_bytes or type(content.get('bytes')) is not int or content['bytes'] != len(data)
            or content.get('sha256') != hashlib.sha256(data).hexdigest()
            or not isinstance(content.get('filename'), str) or not isinstance(content.get('mimeType'), str)):
        raise ValueError('invalid_connector_media')
    return ChannelFile(content['filename'], content['mimeType'], data)
