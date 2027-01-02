"""Exercise the actual legacy phone history projection with fictional rows only."""
import json
from pathlib import Path
from unittest.mock import patch

import pytest
from universal_userio import call_audio
from universal_userio.store import SQLiteUserIOStore

FIXTURES = Path(__file__).resolve().parents[1] / 'rust/userio-read-store/tests/fixtures'


def reference():
    with patch.dict('os.environ', {'USERIO_CORE_READ_VALIDATION': 'python'}, clear=True):
        store = SQLiteUserIOStore(':memory:')
        try:
            with store._connection:
                for name in ('ordinary_history_enrichment.sql', 'ordinary_history_completion.sql', 'phone_direct_history.sql'):
                    store._connection.executescript((FIXTURES / name).read_text())
            with patch.object(call_audio, 'archive_for', side_effect=AssertionError('unexpected archive read')):
                empty = call_audio.enrich(store.conversation('phone', user_id='owner-a'), user_id='owner-a', store=store)
                populated = call_audio.enrich(store.conversation('phone-chat', user_id='fictional-owner'), user_id='fictional-owner', store=store)
                page = store.phone_history_page('phone-chat', before_message_id='phone-d', limit=1, user_id='fictional-owner')
                call_audio.enrich(dict(populated, messages=page['messages']), user_id='fictional-owner', store=store)
                assert store.conversation('phone', user_id='owner-b') is None
                assert store.conversation('phone-chat', user_id='fictional-other') is None
                with pytest.raises(KeyError):
                    store.phone_history_page('phone-chat', before_message_id='phone-d', limit=1, user_id='fictional-other')
            # A syntactically valid archive event is different: legacy will
            # attempt the archive effect. An unavailable effect is not positive
            # evidence of absence, hence the native custody refusal remains.
            with patch.object(call_audio, 'archive_for', side_effect=OSError('synthetic unavailable')) as attempt:
                archive = call_audio.enrich(store.conversation('phone-unverified-archive', user_id='fictional-owner'), user_id='fictional-owner', store=store)
                assert attempt.call_count == 1
                assert all('call_audio' not in message for message in archive['messages'])
            return {'empty': empty, 'populated': populated, 'terminal_page': page}
        finally:
            store.close()


def test_legacy_phone_detail_and_terminal_page_without_archive_effect():
    assert reference() == json.loads((FIXTURES / 'phone_direct_history.json').read_text())
