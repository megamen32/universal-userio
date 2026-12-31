"""Selected existing voice call registry; no new caller/account authority."""
from dataclasses import fields
import hashlib
import json
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_prepared_registry_for,
)

_ROUTE_FIELDS = ("session_id", "session_harness", "call_mode", "voice_transport", "voice_target")
_PEER_FIELDS = frozenset(("account_ref", "peer_ref", "peer_label"))
_MISSING = object()


class NativePreparedCalls:
    def __init__(self, native, prepared_type):
        self._native = native
        self._prepared_type = prepared_type
        self._immutable_fields = tuple(f.name for f in fields(prepared_type) if f.name not in _PEER_FIELDS)

    def _metadata(self, value):
        if type(value) is not self._prepared_type:
            raise ValueError("invalid prepared call payload")
        # Bind every original context field, including private proofs, but
        # retain only its digest alongside the typed route in Rust.
        context = json.dumps(value.agent_context, sort_keys=True, ensure_ascii=True,
                             separators=(",", ":"), allow_nan=False).encode("ascii")
        fingerprint = hashlib.sha256(context).hexdigest()
        return (value.created_at, (value.account_ref, value.peer_ref, value.peer_label),
                tuple(value.agent_context.get(key) for key in _ROUTE_FIELDS) +
                (value.host_answered_incoming, value.matrix_inbound_transport, fingerprint))

    def _decode(self, record):
        if record is None:
            return None
        created, peer, route, value = record
        if self._metadata(value) != (created, peer, route):
            raise ValueError("prepared call metadata changed")
        return value

    def __len__(self):
        return self._native.len()

    def __contains__(self, key):
        return self._native.contains(key)

    def __getitem__(self, key):
        value = self.get(key, _MISSING)
        if value is _MISSING:
            raise KeyError(key)
        return value

    def __setitem__(self, key, value):
        created, peer, route = self._metadata(value)
        previous = self.get(key)
        # Existing connector binding uses dataclasses.replace for the three
        # peer fields; immutable original speech/context objects must remain.
        if previous is not None and any(
                getattr(previous, name) is not getattr(value, name) for name in self._immutable_fields):
            raise ValueError("prepared call refinement changed immutable context")
        self._native.put(key, created, peer, route, value)

    def get(self, key, default=None):
        value = self._decode(self._native.get(key))
        return default if value is None else value

    def pop(self, key, default=_MISSING):
        value = self._decode(self._native.pop(key))
        if value is None:
            if default is _MISSING:
                raise KeyError(key)
            return default
        return value

    def prune(self, now):
        self._native.prune(now)


def create_prepared_registry(prepared_type):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return {}
    factory = native_voice_prepared_registry_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return NativePreparedCalls(factory(), prepared_type)


def prune_prepared_calls(registry, now):
    if isinstance(registry, NativePreparedCalls):
        registry.prune(now)
        return
    cutoff = now - 300
    for call_id, prepared in list(registry.items()):
        if prepared.created_at < cutoff:
            registry.pop(call_id, None)
