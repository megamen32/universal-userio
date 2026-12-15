import pytest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry


@pytest.mark.parametrize('response,expected', [
    ({'ok': False, 'error': {'code': 'forbidden', 'effect': 'none'}}, 'none'),
    ({'ok': False, 'error': {'code': 'unavailable', 'effect': 'none'}}, 'unknown'),
    ({'ok': False, 'error': {'code': 'invented', 'effect': 'none'}}, 'unknown'),
    ({'ok': False, 'error': {'code': 'forbidden'}}, 'unknown'),
    ({'ok': True, 'effect': 'accepted', 'result': {'status': 'sent', 'peer_ref': 'wrong', 'message_ref': 'm'}}, 'unknown'),
    ({'ok': True, 'effect': 'accepted', 'result': {'status': 'sent', 'peer_ref': 'peer', 'message_ref': ''}}, 'unknown'),
])
def test_draft_effects_fail_closed(response, expected):
    class Connector:
        def capabilities(self): return ['reply']
        def execute(self, request):
            return {'version': 1, 'request_id': request['request_id'], **response}
    registry = ConnectorRegistry({('user', 'account'): [Connector()]})
    with pytest.raises(ConnectorError) as caught:
        registry.execute('user', 'account', 'reply', {'kind': 'draft', 'peer_ref': 'peer'}, 'request')
    assert caught.value.effect == expected
