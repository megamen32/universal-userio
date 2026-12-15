"""Registry adapter for an already validated local Telegram text send."""


class TelegramApprovedConnector:
    def __init__(self, send):
        self.send = send

    def capabilities(self):
        return ['reply']

    def execute(self, request):
        receipt = self.send()
        return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'peer_ref': request['input']['peer_ref'],
                           'message_ref': receipt}}
