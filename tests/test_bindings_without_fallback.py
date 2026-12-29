import pytest


def test_local_prepare_refuses_without_registered_account():
    from universal_userio.local_draft_connector import prepare_local

    with pytest.raises(Exception, match='account connector binding is required'):
        prepare_local(object(), object(), 'user', object(), False)


def test_dated_connector_fallback_markers_are_gone():
    from pathlib import Path

    root = Path(__file__).parents[1] / 'src' / 'universal_userio'
    text = ''.join(path.read_text() for path in (
        root / 'connector_draft.py', root / 'connector_contract.py',
        root / 'local_draft_connector.py'))
    assert 'REMOVE_AFTER 2027-01-10' not in text
    assert 'REMOVE_AFTER 2027-01-17' not in text
