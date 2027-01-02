"""Existing Gmail reader and selected pure visible-text formatting, fake transport only."""
import json
import os
import re
import unittest
from unittest.mock import Mock, patch

from universal_userio.channels.gmail import HimalayaReader, html_to_accessible_text
from universal_userio import gmail_ingress, rust_core_binding


HTML = ('<html><head>not displayed</head><body><p> First&nbsp; \t word </p>'
        '<div style="display:none">hidden fixture text</div>'
        '<img src="https://fixture.invalid/tracking" alt=" alternate "/>'
        '<div>line\u001cline\u0085next\u2028final</div><script>hidden script</script>'
        '</body></html>')


class GmailVisibleTextBinding(unittest.TestCase):
    def test_existing_reader_preserves_visible_text_and_legacy_rollback(self):
        calls = []

        def evaluator(raw):
            request = json.loads(raw)
            self.assertEqual(request['operation'], 'mail.normalize_visible_html')
            self.assertEqual(set(request['input']), {'visible_text'})
            text = request['input']['visible_text']
            for excluded in ('not displayed', 'hidden fixture', 'hidden script', 'tracking'):
                self.assertNotIn(excluded, text)
            calls.append(text)
            lines = [re.sub(r'[\t \f\v]+', ' ', line).strip()
                     for line in text.replace('\xa0', ' ').splitlines()]
            result = '\n'.join(line for line in lines if line).strip()
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': {'text': result}}).encode()

        outputs = []
        for selected in (None, evaluator):
            reader = HimalayaReader('unused-fixture', 'fixture', html_text_evaluator=selected)
            reader._run = Mock(return_value={'parts': [{'body': {'Html': HTML}}], 'html_body': [0]})
            msg = reader._read({'id': 'fixture-msg', 'from': [{'email': 'sender@example.test'}]})
            self.assertEqual(msg.body, 'First word\nalternate\nline\nline\nnext\nfinal')
            reader._run.assert_called_once_with('--backend', 'imap', '--json', 'message',
                                               'read', '-m', 'Inbox', 'fixture-msg')
            outputs.append(msg)
        self.assertEqual(outputs[0], outputs[1])
        self.assertEqual(len(calls), 1)
        self.assertEqual(html_to_accessible_text(HTML), outputs[0].body)

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE") == "1", "installed native core CI only")
    def test_installed_native_reader_matches_legacy(self):
        from _userio_core import evaluate
        reader = HimalayaReader('unused-fixture', 'fixture', html_text_evaluator=evaluate)
        reader._run = Mock(return_value={'parts': [{'body': {'Html': HTML}}], 'html_body': [0]})
        message = reader._read({'id': 'fixture-msg', 'from': [{'email': 'sender@example.test'}]})
        self.assertEqual(message.body, html_to_accessible_text(HTML))
        self.assertEqual(message.body, 'First word\nalternate\nline\nline\nnext\nfinal')
        reader._run.assert_called_once()

    def test_selected_invalid_result_does_not_fall_back(self):
        def malformed(raw):
            request = json.loads(raw)
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': {'text': False}}).encode()
        with self.assertRaises(rust_core_binding.CoreBindingError):
            html_to_accessible_text(HTML, evaluator=malformed)

    def test_runtime_selects_one_evaluator_for_reader_and_sink(self):
        marker = Mock(side_effect=AssertionError('no real provider or evaluator in this fixture'))
        for selected in (marker, None):
            with self.subTest(native=selected is not None):
                def poll(sink, readers, *, limit):
                    self.assertIs(sink._mail_body_evaluator, selected)
                    self.assertIs(readers['fixture']._html_text_evaluator, selected)
                    return 0
                with patch.dict(gmail_ingress.os.environ, {'USERIO_API_TOKEN': 'synthetic-unused'}, clear=True), \
                     patch.object(gmail_ingress, 'accounts_from_file', return_value=('fixture',)), \
                     patch.object(gmail_ingress, 'himalaya_mailbox_addresses', return_value={'fixture': ''}), \
                     patch.object(gmail_ingress, 'poll_once', side_effect=poll), \
                     patch.object(rust_core_binding, 'configured_read_evaluator', return_value=selected) as select:
                    self.assertEqual(gmail_ingress.main(['--once']), 0)
                    select.assert_called_once_with()


if __name__ == '__main__':
    unittest.main()
