"""Synthetic selected Telegram SDK display metadata, after an existing read effect."""
import asyncio
import json
import unittest
from types import SimpleNamespace as N
from unittest.mock import AsyncMock

from universal_userio.channels.telegram import TelegramAPI
from universal_userio.rust_core_binding import CoreBindingError


def evaluator(handler):
    def run(raw):
        request = json.loads(raw)
        assert request['version'] == 1
        return json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': True,
                           'result': handler(request['operation'], request['input'])}).encode()
    return run


def retrieved(document_mime=None, file_mime=None, photo=None, filename=None, data=b'fixture'):
    return N(id=17, document=N(mime_type=document_mime), file=N(mime_type=file_mime, name=filename),
             photo=photo, download_media=AsyncMock(return_value=data))


class TelegramMediaDisplayBinding(unittest.TestCase):
    def test_selected_download_projects_only_received_metadata_and_preserves_bytes(self):
        for document, file, photo, name, mime in (
                ('application/pdf', 'image/png', None, 'fixture.pdf', 'application/pdf'),
                ('', 'image/png', None, '', 'image/png'),
                (None, '', None, None, ''),
                (None, None, None, None, None),
                (None, '', False, 'фото.jpg', 'image/jpeg')):
            with self.subTest(document=document, file=file, photo=photo):
                raw = retrieved(document, file, photo, name)
                calls = []
                def handle(operation, inputs):
                    raw.download_media.assert_awaited_once_with(bytes)
                    self.assertEqual(operation, 'telegram.project_media_metadata')
                    self.assertEqual(inputs, {'document_mime': document, 'file_mime': file,
                                             'has_photo': photo is not None, 'filename': name})
                    calls.append(inputs)
                    return {'mime_type': mime, 'filename': name}
                selected = TelegramAPI(N(), projection_evaluator=evaluator(handle))
                result = asyncio.run(selected.download(42, raw))
                legacy_raw = retrieved(document, file, photo, name)
                expected = asyncio.run(TelegramAPI(N()).download(42, legacy_raw))
                self.assertEqual(result, expected)
                self.assertEqual(result.data, b'fixture')
                self.assertEqual(len(calls), 1)
                legacy_raw.download_media.assert_awaited_once_with(bytes)

    def test_selected_failure_has_no_python_fallback_or_repeat_effect(self):
        for reply in ({'mime_type': 'image/png'}, {'mime_type': 17, 'filename': None},
                      {'mime_type': 'image/png', 'filename': 'unexpected'}):
            raw = retrieved(file_mime='image/png')
            selected = TelegramAPI(N(), projection_evaluator=evaluator(lambda *_: reply))
            with self.assertRaises(CoreBindingError):
                asyncio.run(selected.download(42, raw))
            raw.download_media.assert_awaited_once_with(bytes)

    def test_missing_bytes_still_fail_before_selected_projection(self):
        raw = retrieved(data=None)
        selected = TelegramAPI(N(), projection_evaluator=lambda _: self.fail('unexpected projection'))
        with self.assertRaises(LookupError):
            asyncio.run(selected.download(42, raw))
        raw.download_media.assert_awaited_once_with(bytes)


if __name__ == '__main__':
    unittest.main()
