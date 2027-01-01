"""One file of an approved draft: checked, staged on the host and sent once with its caption."""
import base64
import hashlib

import pytest
import test_profile
from test_offline import message
from test_profile import ACCOUNT, world  # noqa: F401

GIF = b'GIF89a' + b'synthetic' * 100_000
TEXT = 'Так выглядит кабинет'
BOLD = [{'type': 'bold', 'offset': 0, 'length': 3}]


class MediaHost(test_profile.Host):
    """The same host, one that also reads a chat and sends files."""
    def __init__(self):
        super().__init__()
        self.methods = [*self.methods, 'get_entity', 'send_file', 'download_media']
        self.capabilities = ['rpc', 'formatting_entities']
        self.sent = []
        self.downloads = []
        self.download_peer = 42

    def operation(self, method, args):
        if method == 'get_entity':
            return dict(id=42)
        if method == 'get_messages':
            self.calls.append(method)
            if args.get('ids'):
                assert args == {'entity': '42', 'ids': [7]}
                return [dict(message(7), peer_id=self.download_peer,
                             media={'kind': 'document', 'media_handle': 'fixture-file-7'})]
            return [] if args.get('offset_id') else [message(7)]
        if method == 'download_media':
            self.downloads.append(args['media'])
            return {'filename': 'document.txt', 'mimeType': 'text/plain',
                    'dataBase64': base64.b64encode(b'fixture').decode()}
        if method in ('send_file', 'send_message'):
            self.calls.append(method)
            data = self.uploads.pop(args['upload_handle']) if method == 'send_file' else None
            self.sent.append((args, data))
            return message(8, True)
        return super().operation(method, args)


@pytest.fixture(autouse=True)
def media_host(monkeypatch):
    monkeypatch.setattr(test_profile, 'Host', MediaHost)


def prepare(call, text=TEXT, data=GIF, **extra):
    surface = call.__closure__[0].cell_contents
    assert call('account_read', 'profile', peer_ref='42', identifier='katya')['ok']
    chat = call('account_read', 'conversation', peer_ref='42')['result']
    draft = surface.dispatch('userio.messages.prepare', {
        'conversation_id': chat['conversation_id'], 'text': text, 'request_id': 'f' * 32, 'media': [{
            'filename': 'cabinet.gif', 'mime_type': 'image/gif', 'sha256': hashlib.sha256(data).hexdigest(),
            'data_base64': base64.b64encode(data).decode()}], **extra})
    assert draft['ok'], draft
    return surface, dict(draft_id=draft['draft_id'], confirm=True, expected_text=text,
                         expected_chat_id=chat['conversation_id'], expected_attachments=draft['expected_attachments'])


def test_a_file_goes_out_once_with_its_caption_and_styles(world):  # noqa: F811
    host, call = world
    assert call('account_read', 'flags')['flags']['media_send']
    surface, draft = prepare(call, entities=BOLD)
    for _ in range(2):
        sent = surface.dispatch('userio.messages.send', draft)
        assert sent['ok'] and sent['delivery_status'] == 'delivered', sent
    [(args, data)] = host.sent
    assert data == GIF
    assert (args['message'], args['file_name'], args['mime_type']) == (TEXT, 'cabinet.gif', 'image/gif')
    assert args['formatting_entities']


def test_a_file_needs_no_caption(world):  # noqa: F811
    host, call = world
    surface, draft = prepare(call, text='')
    assert surface.dispatch('userio.messages.send', draft)['ok']
    assert host.sent[0][0]['message'] == ''


def test_a_lost_answer_does_not_send_the_file_twice(world):  # noqa: F811
    host, call = world
    host.lose = 'send_file'
    surface, draft = prepare(call)
    assert surface.dispatch('userio.messages.send', draft)['delivery_status'] == 'delivered'
    assert len(host.sent) == 1


@pytest.mark.parametrize('change', [
    dict(sha256='0' * 64), dict(data_base64='?'), dict(filename=' '), None])
def test_a_broken_file_reaches_nobody(world, change):  # noqa: F811
    host, call = world
    surface = call.__closure__[0].cell_contents
    item = dict(filename='a.gif', mime_type='image/gif', size=len(GIF), sha256=hashlib.sha256(GIF).hexdigest(),
                data_base64=base64.b64encode(GIF).decode())
    files = [item, item] if change is None else [item | change]
    http = surface._service.connector_registry.select(surface._store.owner().user_id, ACCOUNT, 'media_send')
    answer = http.execute(dict(version=1, request_id='bad:1', account_ref=ACCOUNT, operation='media_send', input=dict(
        kind='draft', conversation_id='room', peer_ref='42', text=TEXT, reply_to=None, attachments=files)))
    assert not answer['ok'] and answer['error']['effect'] == 'none'
    assert host.sent == []


def test_session_host_has_media_download_operation():
    from pathlib import Path
    account = (Path(__file__).parent / 'src' / 'account.rs').read_text()
    assert '"download"' in account
    assert '"download_media"' in account


def test_messenger_download_resolves_handle_for_exact_stored_message(world):
    from universal_userio.contracts import InboxMessage, UserPrincipal
    from universal_userio.messenger import Messenger
    from universal_userio.connector_contract import ConnectorError

    host, call = world
    surface = call.__closure__[0].cell_contents
    store, service = surface._store, surface._service
    user = store.owner().user_id
    mid = ACCOUNT + '|42:7'
    cid, _ = service.receive(InboxMessage('telegram', mid, '42', 'file', 1700000000,
        peer_id='42', attachments=({'kind': 'document', 'filename': 'document.txt'},)),
        route_id='telegram', account_ref=ACCOUNT)
    messenger = Messenger(store, service, UserPrincipal(user, 'fixture', 'owner'))
    content = messenger.media(ACCOUNT, cid, mid)['content']
    assert base64.b64decode(content['dataBase64']) == b'fixture'
    assert host.downloads == ['fixture-file-7']
    host.download_peer = 43
    with pytest.raises(ConnectorError):
        messenger.media(ACCOUNT, cid, mid)
    assert host.downloads == ['fixture-file-7']
    # The wrong index must fail for the correct peer, not the prior mismatch.
    host.download_peer = 42
    prior_reads = host.calls.count('get_messages')
    with pytest.raises(ConnectorError):
        messenger.media(ACCOUNT, cid, mid, attachment_index=1)
    assert host.calls.count('get_messages') == prior_reads
    assert host.downloads == ['fixture-file-7']

    # Existing voice transcription can still submit a direct scoped handle.
    content = service.connector_registry.execute(user, ACCOUNT, 'download',
        {'media_handle': 'fixture-voice-7'})
    assert base64.b64decode(content['dataBase64']) == b'fixture'
    assert host.downloads == ['fixture-file-7', 'fixture-voice-7']
