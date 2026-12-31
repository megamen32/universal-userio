"""DION public history body projection; every effect is fictional and mocked."""
import json
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from universal_userio import dion_chat
from universal_userio.dion_history_connector import DionHistoryConnector
from universal_userio.rust_core_binding import CoreBindingError


class DionBodyProjectionBinding(unittest.TestCase):
    def test_existing_history_connector_selects_pure_projection_or_rollback(self):
        rows = [
            {'conversation_id': 'room', 'message_id': 'm1', 'created_at': 1,
             'content': '  hello  ', 'formatted_content': {'elements': 5}},
            {'conversation_id': 'room', 'message_id': 'm2', 'created_at': 2,
             'formatted_content': {'elements': [{'text': '  first'}, {}, {'text': ' second  '}]}},
        ]
        rows.append({'conversation_id': 'room', 'message_id': 'm3', 'created_at': 3,
                     'attachments': [{'id': 'fixture-file', 'name': 'fiction.txt'}]})
        calls = []

        def selected(raw):
            request = json.loads(raw)
            self.assertEqual(request['operation'], 'dion.project_body')
            payload = request['input']
            self.assertEqual(set(payload), {'plain', 'formatted_parts', 'has_attachments'})
            calls.append(payload)
            text = payload['plain'].strip() or ''.join(payload['formatted_parts']).strip()
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': text or ('[Вложение DION]' if payload['has_attachments'] else '')}).encode()

        responses = []
        for evaluator in (None, selected):
            store = Mock(_core_read_evaluator=evaluator)
            store.accounts.return_value = [{'id': 'account', 'provider': 'dion',
                                             'enabled': True, 'capabilities': ['read']}]
            store.conversation.return_value = {'account_ref': 'account', 'source': 'dion',
                                               'peer_id': 'room'}
            client = Mock()
            client.history.return_value = {'messages': rows}
            project = Mock(side_effect=lambda chat, value: {'at': value['received_at'],
                         'source': {'provider_message_id': value['message_id']}, 'body': value['body']})
            with patch.object(dion_chat, '_client', return_value=(client, {'provider_user_id': 'own'})),                  patch('universal_userio.messenger.Messenger', return_value=SimpleNamespace(_project=project)):
                response = DionHistoryConnector(store, object(), 'fixture-user', 'account').execute({
                    'version': 1, 'request_id': 'fixture-request', 'operation': 'history.refresh',
                    'account_ref': 'account', 'input': {'conversation_id': 'fixture-chat', 'limit': 3, 'cursor': ''}})
            self.assertTrue(response['ok'])
            client.history.assert_called_once_with('room', after='', limit=3)
            self.assertEqual([x['body'] for x in response['result']['messages']], ['hello', 'first second', '[Вложение DION]'])
            responses.append(response)
        self.assertEqual(responses[0], responses[1])
        self.assertEqual(calls, [
            {'plain': '  hello  ', 'formatted_parts': [], 'has_attachments': False},
            {'plain': '', 'formatted_parts': ['  first', ' second  '], 'has_attachments': False},
            {'plain': '', 'formatted_parts': [], 'has_attachments': True},
        ])

    def test_selected_invalid_result_never_falls_back(self):
        def invalid(raw):
            request = json.loads(raw)
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': {'not': 'text'}}).encode()
        with self.assertRaises(CoreBindingError):
            dion_chat._projected_body({'content': 'fixture'}, invalid)


    def test_selected_failure_returns_unknown_before_projection(self):
        store = Mock(_core_read_evaluator=Mock(side_effect=RuntimeError('synthetic effect failure')))
        store.accounts.return_value = [{'id': 'account', 'provider': 'dion',
                                         'enabled': True, 'capabilities': ['read']}]
        store.conversation.return_value = {'account_ref': 'account', 'source': 'dion',
                                           'peer_id': 'room'}
        client = Mock()
        client.history.return_value = {'messages': [{'conversation_id': 'room',
            'message_id': 'm1', 'created_at': 1, 'content': 'fixture'}]}
        project = Mock()
        with patch.object(dion_chat, '_client', return_value=(client, {'provider_user_id': 'own'})), \
             patch('universal_userio.messenger.Messenger', return_value=SimpleNamespace(_project=project)):
            response = DionHistoryConnector(store, object(), 'fixture-user', 'account').execute({
                'version': 1, 'request_id': 'fixture-request', 'operation': 'history.refresh',
                'account_ref': 'account', 'input': {'conversation_id': 'fixture-chat', 'limit': 1, 'cursor': ''}})
        self.assertEqual(response, {'version': 1, 'request_id': 'fixture-request',
                                    'ok': False, 'error': {'code': 'unknown'}})
        project.assert_not_called()
        client.history.assert_called_once_with('room', after='', limit=1)
