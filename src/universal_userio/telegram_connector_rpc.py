"""Selected state for existing Telegram worker's connector IPC, no MTProto."""
from .rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_telegram_connector_rpc_for,
)


class LegacyConnectorRpc:
    def __init__(self):
        self.counter=0
        self.pending={}
        self.update_counter=0
        self.update=None

    def begin_rpc(self):
        if len(self.pending)>=64:raise BufferError("connector RPC queue exceeded")
        self.counter+=1
        key=str(self.counter)
        self.pending[key]=False
        return key

    def accept_rpc(self,key):
        if self.pending.get(key) is not False:return False
        self.pending[key]=True
        return True

    def end_rpc(self,key):
        self.pending.pop(key,None)

    def begin_update(self):
        if self.update is not None:return None
        self.update_counter+=1
        self.update=self.update_counter
        return self.update

    def end_update(self,token):
        if self.update==token:self.update=None


def create_telegram_connector_rpc():
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacyConnectorRpc()
    factory=native_telegram_connector_rpc_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory()
