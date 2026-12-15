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


RAW = {'max': max_raw, 'dion': dion_raw}
METADATA = {'max': max_metadata, 'dion': dion_metadata}
