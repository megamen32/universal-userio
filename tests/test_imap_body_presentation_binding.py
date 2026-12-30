"""Existing generic IMAP poller with fictional decoded messages and mocked transport."""
from email.message import EmailMessage
import json
import os
import re
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from universal_userio import account_connections as connect, rust_core_binding


def fixture(content=None, *, html=False, attachment_only=False):
    message = EmailMessage()
    message['From'] = 'fiction@example.test'
    message['Subject'] = 'Fixture subject'
    message['Date'] = 'Fri, 01 Jan 2021 12:00:00 +0000'
    if attachment_only:
        message.add_attachment(b'fiction', maintype='application', subtype='octet-stream')
    else:
        message.set_content(content, subtype='html' if html else 'plain')
    return message.as_bytes()


def fixture_packets():
    return [
        fixture(''), fixture('\u001c \t '), fixture('  ' + 'é' * 50_001 + '  '),
        fixture('<p> First&nbsp; word </p><div hidden>invisible fixture</div>', html=True),
        fixture(attachment_only=True),
    ]


class FakeImap:
    def __init__(self, packets):
        self.packets = packets
        self.calls = []
    def __enter__(self):
        return self
    def __exit__(self, *args):
        return False
    def login(self, *args):
        self.calls.append(('login',))
    def select(self, box, readonly=False):
        self.calls.append(('select', box, readonly))
        return 'OK', [str(len(self.packets)).encode()]
    def response(self, name):
        assert name == 'UIDVALIDITY'
        return 'UIDVALIDITY', [b'7']
    def uid(self, operation, *args):
        self.calls.append((operation, *args))
        if operation == 'search':
            return 'OK', [' '.join(str(i + 1) for i in range(len(self.packets))).encode()]
        assert operation == 'fetch' and args[1] == '(BODY.PEEK[])'
        return 'OK', [(b'', self.packets[int(args[0]) - 1])]


class ImapBodyPresentationBinding(unittest.TestCase):
    def poll(self, evaluator, packets, service=None):
        store = SimpleNamespace(_core_read_evaluator=evaluator, user_preference=Mock(return_value=None),
                                set_user_preference=Mock())
        if service is None:
            service = SimpleNamespace()
        service._store = store
        service.receive = Mock()
        fake = FakeImap(packets)
        owner = {'user_id': 'fiction-user', 'account_id': 'email:fixture', 'host': 'fixture.invalid',
                 'port': 993, 'username': 'fixture', 'password': 'synthetic-unused'}
        with patch.object(connect.imaplib, 'IMAP4_SSL', return_value=fake), \
             patch.object(connect.ssl, 'create_default_context', return_value=object()):
            connect.UserAccountPoller(service, vault=Mock()).poll_imap(owner)
        return service, fake

    def test_selected_imap_matches_legacy_body_and_effects(self):
        packets = fixture_packets()
        operations = []

        def selected(raw):
            request = json.loads(raw)
            operation, payload = request['operation'], request['input']
            operations.append(operation)
            if operation == 'mail.normalize_visible_html':
                self.assertEqual(set(payload), {'visible_text'})
                text = payload['visible_text']
                self.assertNotIn('invisible fixture', text)
                lines = [re.sub(r'[\t \f\v]+', ' ', line).strip()
                         for line in text.replace('\xa0', ' ').splitlines()]
                value = '\n'.join(line for line in lines if line)
            else:
                self.assertEqual(operation, 'mail.project_imap_body')
                self.assertEqual(set(payload), {'body'})
                value = payload['body'].strip()[:50_000] or '[письмо без текста]'
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': {'text': value}}).encode()

        legacy, first_transport = self.poll(None, packets)
        native, next_transport = self.poll(selected, packets)
        self.assertEqual(first_transport.calls, next_transport.calls)
        self.assertEqual(legacy.receive.call_args_list, native.receive.call_args_list)
        self.assertEqual(legacy._store.set_user_preference.call_args_list,
                         native._store.set_user_preference.call_args_list)
        prefix = 'Тема: Fixture subject\n\n'
        self.assertEqual([call.args[0].body for call in native.receive.call_args_list], [
            prefix + '[письмо без текста]', prefix + '[письмо без текста]',
            prefix + 'é' * 50_000, prefix + 'First word', prefix + '[письмо без текста]',
        ])
        self.assertEqual(operations, ['mail.project_imap_body'] * 3 +
                         ['mail.normalize_visible_html', 'mail.project_imap_body', 'mail.project_imap_body'])
        for index, call in enumerate(native.receive.call_args_list, 1):
            self.assertEqual(call.args[0].message_id, f'email:fixture:7:{index}')
            self.assertEqual(call.kwargs, {'route_id': 'email-read-only', 'user_id': 'fiction-user',
                                         'account_ref': 'email:fixture'})

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE") == "1", "installed native core CI only")
    def test_installed_native_imap_matches_legacy(self):
        from _userio_core import evaluate
        packets = fixture_packets()
        legacy, first_transport = self.poll(None, packets)
        native, next_transport = self.poll(evaluate, packets)
        self.assertEqual(first_transport.calls, next_transport.calls)
        self.assertEqual(legacy.receive.call_args_list, native.receive.call_args_list)
        self.assertEqual(legacy._store.set_user_preference.call_args_list,
                         native._store.set_user_preference.call_args_list)
        self.assertEqual(len(native.receive.call_args_list), 5)
        self.assertEqual(len(native.receive.call_args_list[2].args[0].body),
                         len('Тема: Fixture subject\n\n') + 50_000)

    def test_selected_failure_never_commits_message_or_cursor(self):
        def malformed(raw):
            request = json.loads(raw)
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': {'text': False}}).encode()
        service = SimpleNamespace()
        with self.assertRaises(rust_core_binding.CoreBindingError):
            self.poll(malformed, [fixture('fiction')], service)
        service.receive.assert_not_called()
        service._store.set_user_preference.assert_not_called()


if __name__ == '__main__':
    unittest.main()
