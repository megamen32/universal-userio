"""Selected existing voice call registry; no new caller/account authority."""
from collections.abc import MutableMapping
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

    def consume(self,key):
        # Validate the original opaque payload before native atomically records
        # actual attachment. No caller/event-loop suspension between them.
        previous=self.get(key)
        if previous is None:
            return None
        value=self._decode(self._native.consume(key))
        if value is not previous:
            raise CoreBindingError()
        return value

    def begin_origin(self,key):
        self._native.begin_origin(key)

    def poll_origin(self,key):
        value=self._native.poll_origin(key)
        if type(value) is not int or value not in (0,1,2):
            raise CoreBindingError()
        return value

    def end_origin(self,key):
        self._native.end_origin(key)

    def prune(self, now):
        self._native.prune(now)


class LegacyPreparedCalls(MutableMapping):
    """Explicit rollback tracks actual consume separately from removal."""
    def __init__(self,entries=None):
        self._entries={} if entries is None else entries
        self._origins={}

    def __getitem__(self,key):
        return self._entries[key]

    def __setitem__(self,key,value):
        if key in self._origins and key not in self._entries:
            raise ValueError("prepared call watched binding changed")
        self._entries[key]=value

    def __delitem__(self,key):
        del self._entries[key]

    def __iter__(self):
        return iter(self._entries)

    def __len__(self):
        return len(self._entries)

    def consume(self,key):
        entry=self._entries.get(key)
        if entry is None:
            return None
        watch=self._origins.get(key)
        if watch is not None and entry is not watch[2]:
            raise ValueError("prepared call watched binding changed")
        entry=self._entries.pop(key)
        if watch is not None and watch[1]==0:
            watch[1]=1
        return entry

    def begin_origin(self,key):
        if key not in self._entries or key in self._origins:
            raise ValueError("invalid prepared origin watch")
        self._origins[key]=[70,0,self._entries[key]]

    def poll_origin(self,key):
        watch=self._origins[key]
        if watch[1]:
            return watch[1]
        if key not in self._entries or not watch[0]:
            watch[1]=2
            return 2
        watch[0]-=1
        return 0

    def end_origin(self,key):
        del self._origins[key]


def retain_prepared_registry(registry):
    if isinstance(registry,(NativePreparedCalls,LegacyPreparedCalls)):
        return registry
    # Caller-injected legacy mappings retain their original backing store.
    return LegacyPreparedCalls(registry)


def consume_prepared_call(registry,key):
    if isinstance(registry,(NativePreparedCalls,LegacyPreparedCalls)):
        return registry.consume(key)
    # Independent direct legacy consumers do not hold an outbound watch.
    return registry.pop(key,None)


def create_prepared_registry(prepared_type):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return LegacyPreparedCalls()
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
