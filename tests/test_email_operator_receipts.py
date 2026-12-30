"""SMTP receipts and read-only reconciliation; every transport is offline."""
import asyncio
from email.message import EmailMessage
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from universal_userio.channels.email import EmailChannel, SmtpImapTransport, _parse_email_message, email_env_config

def test_smtp_wire_has_the_returned_message_id_and_date(monkeypatch):
    config=email_env_config({'USERIO_SMTP_HOST':'smtp.example.test','USERIO_IMAP_HOST':'imap.example.test','USERIO_EMAIL_ADDRESS':'qa@example.test','USERIO_EMAIL_PASSWORD':'test'})
    transport=SmtpImapTransport(config)
    server=Mock();server.send_message.return_value={}
    monkeypatch.setattr(transport,'_smtp',lambda:server)
    receipt=transport.send(recipient='qa@example.test',body='safe test',subject='test')
    message=server.send_message.call_args.args[0]
    assert receipt.startswith('<') and receipt.endswith('>') and receipt==message['Message-ID']
    assert message['Date']
    server.send_message.assert_called_once()

def test_operator_send_preserves_smtp_receipt_without_claiming_replay_support():
    transport=SimpleNamespace(config=SimpleNamespace(sender='qa@example.test'),
        send=Mock(side_effect=lambda **kwargs: kwargs['message_id']))
    channel=EmailChannel(transport)
    expected=channel.operator_message_id('qa@example.test','test-row')
    assert channel.operator_message_id('qa@example.test','test-row')==expected
    assert channel.operator_message_id('other@example.test','test-row')!=expected
    assert channel.operator_message_id('qa@example.test','other-row')!=expected
    assert 'test-row' not in expected
    result=asyncio.run(channel.send_operator_message('qa@example.test','safe test',idempotency_key='test-row'))
    assert result.id==expected and result.chat_id=='qa@example.test'
    assert 'idempotent_send' not in channel.capabilities
    assert transport.send.call_args.kwargs['message_id']==expected
    transport.send.assert_called_once()
    transport.send.reset_mock()
    transport.send.side_effect=None
    transport.send.return_value='<wrong@example.test>'
    with pytest.raises(ValueError):
        asyncio.run(channel.send_operator_message('qa@example.test','safe test',idempotency_key='test-row'))
    transport.send.assert_called_once()

@pytest.mark.parametrize('change',[None,'body','sender','recipient','message_id'])
def test_confirm_receipt_reads_only_exact_sender_recipient_body_and_message_id(change):
    message=EmailMessage();message['From']='qa@example.test';message['To']='qa@example.test';message['Message-ID']='<delivered@example.test>'
    message.set_content('safe test\nsecond line')
    row=_parse_email_message(108,message.as_bytes())
    if change=='body':row['body']='different text\n'
    if change=='sender':row['sender']='other@example.test'
    if change=='recipient':row['recipients']=['other@example.test']
    if change=='message_id':row['message_id']='<other@example.test>'
    transport=SimpleNamespace(config=SimpleNamespace(sender='qa@example.test'),
        search_uid_by_message_id=Mock(return_value=108),fetch_raw=Mock(return_value=row),send=Mock())
    channel=EmailChannel(transport)
    if change:
        with pytest.raises(ValueError):asyncio.run(channel.confirm_operator_receipt('qa@example.test','safe test\nsecond line','<delivered@example.test>'))
    else:
        result=asyncio.run(channel.confirm_operator_receipt('qa@example.test','safe test\nsecond line','<delivered@example.test>'))
        assert result.id=='<delivered@example.test>'
    transport.send.assert_not_called()


def test_operator_send_uses_pinned_wire_id_and_quit_cannot_erase_ack(monkeypatch):
    cfg=email_env_config({'USERIO_SMTP_HOST':'smtp.example.test','USERIO_IMAP_HOST':'imap.example.test',
        'USERIO_EMAIL_ADDRESS':'qa@example.test','USERIO_EMAIL_PASSWORD':'test'})
    transport=SmtpImapTransport(cfg)
    server=Mock()
    server.send_message.return_value={}
    server.quit.side_effect=OSError('simulated dropped QUIT ACK')
    monkeypatch.setattr(transport,'_smtp',lambda:server)
    channel=EmailChannel(transport)
    receipt=asyncio.run(channel.send_operator_message('recipient@example.test','safe text',idempotency_key='operation-1'))
    assert receipt.id==channel.operator_message_id('recipient@example.test','operation-1')
    assert receipt.id==server.send_message.call_args.args[0]['Message-ID']
    server.send_message.assert_called_once()
    server.quit.assert_called_once()


def test_quit_cannot_overwrite_original_smtp_error(monkeypatch):
    cfg=email_env_config({'USERIO_SMTP_HOST':'smtp.example.test','USERIO_IMAP_HOST':'imap.example.test',
        'USERIO_EMAIL_ADDRESS':'qa@example.test','USERIO_EMAIL_PASSWORD':'test'})
    transport=SmtpImapTransport(cfg)
    server=Mock()
    server.send_message.side_effect=ValueError('original DATA failure')
    server.quit.side_effect=OSError('cleanup error')
    monkeypatch.setattr(transport,'_smtp',lambda:server)
    with pytest.raises(ValueError,match='original DATA failure'):
        transport.send(recipient='qa@example.test',body='safe test',subject='test')
    server.send_message.assert_called_once()


def _sent_fixture(monkeypatch, *, search_uids=b'123', wrong=False):
    cfg=email_env_config({'USERIO_SMTP_HOST':'smtp.example.test','USERIO_IMAP_HOST':'imap.example.test',
        'USERIO_EMAIL_ADDRESS':'qa@example.test','USERIO_EMAIL_PASSWORD':'test'})
    transport=SmtpImapTransport(cfg)
    channel=EmailChannel(transport)
    recipient='recipient@example.test'
    original=channel.operator_message_id(recipient,'op-2')
    wire=EmailMessage()
    wire['From']='qa@example.test'
    wire['To']=recipient
    wire['Message-ID']='<different@userio.local>' if wrong else original
    wire['Subject']='safe text'
    wire.set_content('safe text')
    client=Mock()
    client.list.return_value=('OK',[b'(\\HasNoChildren \\Sent) "/" "[Gmail]/Sent Mail"',
                                   b'(\\HasNoChildren) "/" "my/Sent"'])
    client.select.return_value=('OK',[b'1'])
    def uid(command,*_args):
        if command=='search':
            return 'OK',[search_uids]
        assert command=='fetch'
        return 'OK',[(b'3 (UID 123 BODY[] {1}',wire.as_bytes())]
    client.uid.side_effect=uid
    monkeypatch.setattr(transport,'_imap',lambda:client)
    monkeypatch.setattr(transport,'_smtp',Mock(side_effect=AssertionError('readback must not send')))
    return channel,client,recipient,original


def test_native_sent_readback_uses_readonly_unique_uid_and_peek(monkeypatch):
    channel,client,recipient,original=_sent_fixture(monkeypatch)
    receipt=asyncio.run(channel.confirm_operator_receipt(recipient,'safe text',original))
    assert receipt.id==original
    client.select.assert_called_once_with(b'"[Gmail]/Sent Mail"',readonly=True)
    calls=client.uid.call_args_list
    assert calls[0].args[0]=='search' and original in str(calls[0].args)
    assert calls[1].args==('fetch',b'123','(UID BODY.PEEK[])')
    client.logout.assert_called_once()


@pytest.mark.parametrize('uids,wrong',[(b'',False),(b'123 124',False),(b'123',True)])
def test_missing_duplicate_or_wrong_sent_match_never_proves_acceptance(monkeypatch,uids,wrong):
    channel,client,recipient,original=_sent_fixture(monkeypatch,search_uids=uids,wrong=wrong)
    with pytest.raises(ValueError):
        asyncio.run(channel.confirm_operator_receipt(recipient,'safe text',original))
    if uids!=b'123':
        assert client.uid.call_count==1
    client.logout.assert_called_once()


def test_self_receipt_without_native_sent_uses_readonly_inbox(monkeypatch):
    cfg=email_env_config({'USERIO_SMTP_HOST':'smtp.example.test','USERIO_IMAP_HOST':'imap.example.test',
        'USERIO_EMAIL_ADDRESS':'qa@example.test','USERIO_EMAIL_PASSWORD':'test'})
    transport=SmtpImapTransport(cfg)
    channel=EmailChannel(transport)
    original=channel.operator_message_id('qa@example.test','self-op')
    wire=EmailMessage()
    wire['From']='qa@example.test'
    wire['To']='qa@example.test'
    wire['Subject']='self text'
    wire['Message-ID']=original
    wire.set_content('self text')
    client=Mock()
    client.list.return_value=('OK',[b'(\\HasNoChildren) "/" "my/Sent"'])
    client.select.return_value=('OK',[b'1'])
    client.uid.side_effect=[('OK',[b'123']),('OK',[(b'3 (UID 123 BODY[] {1}',wire.as_bytes())])]
    monkeypatch.setattr(transport,'_imap',lambda:client)
    monkeypatch.setattr(transport,'_smtp',Mock(side_effect=AssertionError('readback must not send')))
    assert asyncio.run(channel.confirm_operator_receipt('qa@example.test','self text',original)).id==original
    client.select.assert_called_once_with(b'INBOX',readonly=True)
    assert client.uid.call_args_list[1].args==('fetch',b'123','(UID BODY.PEEK[])')
