"""Legacy local HTTP attachment adapters and their public error contracts."""
from urllib.parse import quote


def max_metadata(service, user_id, conv, attachments, payload, index):
    from .matrix_max_media import metadata
    if index >= len(attachments):
        return 404, {'error': 'Вложение не найдено'}
    base = f'/v1/conversations/{quote(conv["id"],safe="")}/media/{quote(payload["message_id"],safe="")}/raw'
    for idx, attachment in enumerate(attachments):
        public = metadata(attachment)
        supported = public['kind'] in {'photo', 'sticker', 'audio', 'file', 'video'}
        payload['attachments'][idx].update(public, available=supported,
            download_url=f'{base}?attachment_index={idx}' if supported else None)
    selected = payload['attachments'][index]
    payload.update({key: selected[key] for key in ('kind','filename','content_type','size','available','download_url')})
    payload['reason'] = '' if selected['available'] else 'Это вложение пока нельзя скачать'
    return 200, payload


def dion_metadata(service, user_id, conv, attachments, payload, index):
    if not service._store.capability_enabled('download', user_id=user_id):
        return 403, {'error': 'DION download capability disabled'}
    account = next((a for a in service._store.accounts(user_id=user_id)
        if a['id'] == conv.get('account_ref') and a['provider'] == 'dion'
        and a['enabled'] and 'read' in a['capabilities']), None)
    selected = next((a for a in payload['attachments'] if a['idx'] == index), None)
    if selected is None:
        return 404, {'error': 'DION attachment not found'}
    base = f'/v1/conversations/{quote(conv["id"],safe="")}/media/{quote(payload["message_id"],safe="")}/raw'
    for attachment in payload['attachments']:
        size = attachment.get('size')
        supported = bool(account and attachment.get('attachment_id') and attachment['idx'] < 8
                         and (size is None or 0 <= size <= 20 * 1024 * 1024))
        attachment.update(available=supported, download_url=f'{base}?attachment_index={attachment["idx"]}' if supported else None)
    payload.update({key: selected[key] for key in ('kind','filename','content_type','size','available','download_url')})
    payload['reason'] = '' if selected['available'] else 'DION attachment unavailable'
    return 200, payload


def max_raw(service, user_id, conv, message, index):
    from .matrix_max_media import download
    attachments = service._store.attachments_for_message(source='max',message_id=message['message_id'],user_id=user_id)
    if index >= len(attachments): return 404, {'error': 'Вложение не найдено'}
    try: return 200, download(service, user_id, conv, message, attachment_index=index)
    except (ValueError, RuntimeError, OSError):
        return 503, {'error': 'Не удалось скачать вложение MAX. Допустимый размер — до 2 МБ. Попробуйте позже.'}


def dion_raw(service, user_id, conv, message, index):
    from .dion_chat import download_owned_attachment, DionChatError, DionReauthRequired, DionAuthError
    if not service._store.capability_enabled('download', user_id=user_id):
        return 403, {'error': 'DION download capability disabled'}
    try: return 200, download_owned_attachment(service, user_id, message['message_id'], attachment_index=index)
    except KeyError: return 404, {'error': 'DION attachment not found'}
    except PermissionError: return 403, {'error': 'DION attachment access denied'}
    except DionReauthRequired: return 401, {'error': 'DION reauthentication required'}
    except (DionChatError, DionAuthError, OSError): return 502, {'error': 'DION attachment unavailable or changed'}
    except ValueError: return 400, {'error': 'DION invalid attachment request'}


def vk_metadata(service, user_id, conv, attachments, payload, index):
    if index:
        return 400, {'error': 'Выбор нескольких вложений пока недоступен для этого сервиса'}
    if str(conv.get('account_ref') or '').startswith('vk:'):
        from .vk_web import VKWeb
        VKWeb(service, user_id).conversation(conv['id'], write=False)
    attachment = attachments[0]
    payload.update(available=True, reason='', filename=attachment['filename'],
                   content_type=attachment['content_type'], size=attachment['size'],
                   download_url=f'/v1/conversations/{quote(conv["id"],safe="")}/media/{quote(payload["message_id"],safe="")}/raw')
    return 200, payload


def vk_raw(service, user_id, conv, message, index):
    if index:
        return 400, {'error': 'Выбор нескольких вложений пока недоступен для этого сервиса'}
    if str(conv.get('account_ref') or '').startswith('vk:'):
        from .vk_web import VKWeb
        try:
            file = VKWeb(service, user_id).download(conv['id'], message['message_id'])
        except (ValueError, RuntimeError, OSError) as error:
            return 502, {'error': str(error)}
        from .contracts import ChannelFile
        return 200, ChannelFile(file['filename'], file['content_type'], file['data'])
    from .adapters import VKChannelAdapter
    from .channels.core import AdapterNotSupported
    attachments = service._store.attachments_for_message(source='vk', message_id=message['message_id'], user_id=user_id)
    ref = str(attachments[0].get('attachment_id') or message['message_id']) if attachments else message['message_id']
    record = service._store.attachment_by_id(ref, user_id=user_id)
    if record is not None and str(record.get('message_id') or '') != str(message['message_id']):
        return 404, {'error': 'message not found'}
    try: return 200, VKChannelAdapter(service._store, service, user_id).download(file_ref=ref)
    except KeyError: return 404, {'error': 'message not found'}
    except (AdapterNotSupported, ValueError) as error: return 503, {'error': str(error)}


def telegram_raw(service, user_id, conv, message, index):
    from .http_api import _adapter_for_message
    from .channels.core import AdapterNotSupported
    try:
        return 200, _adapter_for_message(service, message, user_id).download(file_ref=message['message_id'], attachment_index=index)
    except KeyError: return 404, {'error': 'message not found'}
    except (AdapterNotSupported, ValueError) as error: return 503, {'error': str(error)}


# REMOVE_AFTER 2027-01-24: remove download-on-metadata compatibility behavior; registered metadata must not fetch file bytes.
def telegram_metadata(service, user_id, conv, attachments, payload, index):
    status, result = telegram_raw(service, user_id, conv, {'message_id': payload['message_id'], 'source': 'telegram'}, index)
    if status != 200:
        payload['reason'] = result['error']
    else:
        payload.update(available=True, reason='', filename=result.filename, content_type=result.content_type,
                       size=len(result.data), download_url=f'/v1/conversations/{quote(conv["id"],safe="")}/media/{quote(payload["message_id"],safe="")}/raw?attachment_index={index}')
    return 200, payload


# REMOVE_AFTER 2027-01-24: remove this source-keyed raw/metadata fallback table and LocalMedia selection; register owned capabilities.
RAW = {'max': max_raw, 'dion': dion_raw, 'vk': vk_raw, 'telegram': telegram_raw}
METADATA = {'max': max_metadata, 'dion': dion_metadata, 'vk': vk_metadata, 'telegram': telegram_metadata}
METADATA_WITHOUT_ATTACHMENTS = frozenset({'telegram'})
REGISTERED_METADATA = {'max': max_metadata, 'dion': dion_metadata, 'vk': vk_metadata}


# REMOVE_AFTER 2027-03-31: retire legacy local provider raw/metadata adapters after registered
# Rust media read/metadata parity for all enabled accounts. Preserve byte limits, identity and errors.
class LocalMedia:
    def __init__(self, service, user_id, raw, metadata, *, metadata_without_attachments=False, registered_metadata=True):
        self.service, self.user_id = service, user_id
        self.raw, self.describe = raw, metadata
        self.metadata_without_attachments = metadata_without_attachments
        self.registered_metadata = registered_metadata

    def capabilities(self): return ('http.media.download', 'http.media.metadata')
    def download(self, conv, message, index): return self.raw(self.service, self.user_id, conv, message, index)
    def metadata(self, conv, attachments, payload, index):
        return self.describe(self.service, self.user_id, conv, attachments, payload, index)
