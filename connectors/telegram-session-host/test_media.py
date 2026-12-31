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
        self.methods = [*self.methods, 'get_entity', 'send_file']
        self.capabilities = ['rpc', 'formatting_entities']
        self.sent = []

    def operation(self, method, args):
        if method == 'get_entity':
            return dict(id=42)
        if method == 'get_messages':
            self.calls.append(method)
            return [] if args.get('offset_id') else [message(7)]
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
