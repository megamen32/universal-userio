"""Selected playback packet production; transport writes and pacing remain with the host."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_playback_packetizer_for,
)


class _LegacyPacketizer:
    def __init__(self, kind, size, pack):
        self.kind, self.size, self.pack = kind, size, pack
        self.pending = bytearray()

    def push(self, chunk):
        self.pending.extend(chunk)

    def next_packet(self):
        if len(self.pending) < self.size:
            return None
        frame = bytes(self.pending[:self.size])
        del self.pending[:self.size]
        return self.pack(self.kind, frame)

    def finish_packet(self):
        if self.pending:
            frame = bytes(self.pending) + bytes(self.size-len(self.pending))
            self.pending.clear()
            return self.pack(self.kind,frame)
        return None


class _NativePacketizer:
    def __init__(self, native, kind, size):
        self.native = native
        self.header = bytes((kind,)) + size.to_bytes(2,"big")
        self.size = size

    def push(self,chunk):
        self.native.push(bytes(memoryview(chunk)))

    def _checked(self,packet):
        if packet is not None and (type(packet) is not bytes
                or len(packet) != self.size+3 or not packet.startswith(self.header)):
            raise CoreBindingError()
        return packet

    def next_packet(self):
        return self._checked(self.native.next_packet())

    def finish_packet(self):
        return self._checked(self.native.finish_packet())


def create_playback_packetizer(rate,kind,size,pack):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return _LegacyPacketizer(kind,size,pack)
    factory = native_voice_playback_packetizer_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return _NativePacketizer(factory(rate),kind,size)
