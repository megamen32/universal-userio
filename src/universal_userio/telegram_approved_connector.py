"""Registry adapter for an already validated local Telegram text send."""
from .contracts import DeliveryNotSubmittedError


class TelegramApprovedConnector:
    def __init__(self, send):
        self.send = send

    def capabilities(self):
        return ['reply']

    def execute(self, request):
        try:
            receipt = self.send()
        except DeliveryNotSubmittedError:
            return {'version': 1, 'request_id': request['request_id'], 'ok': False,
                    'error': {'code': 'forbidden', 'effect': 'none'}}
        return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'peer_ref': request['input']['peer_ref'],
                           'message_ref': receipt}}
