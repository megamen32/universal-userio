"""MatrixRTC media keys carried by Olm to-device messages (Element X, Element Call).

A current client sends its media key to the devices of the call, not into the
room. matrix-nio decrypts such a message and then drops it as an unknown type,
so the payload is taken at the one place where it is already verified.
"""
from __future__ import annotations

import base64
import binascii
import time
from typing import Any, Mapping

ROOM_TYPE = "io.element.call.encryption_keys"
KEY_TYPES = frozenset({ROOM_TYPE, "m.rtc.encryption_key"})


def media_key(payload: Mapping[str, Any]) -> tuple[str, str, int, str] | None:
    """(room, device, index, key) of one decrypted to-device payload, or None."""
    content = payload.get("content")
    if payload.get("type") not in KEY_TYPES or not isinstance(content, Mapping):
        return None
    room, member = content.get("room_id"), content.get("member")
    device = member.get("claimed_device_id") if isinstance(member, Mapping) else None
    item = content.get("media_key") or content.get("keys")
    if isinstance(item, list):
        item = item[0] if item else None
    if not (isinstance(room, str) and room and isinstance(device, str) and device
            and isinstance(item, Mapping)):
        return None
    index, key = item.get("index"), item.get("key")
    if type(index) is not int or not 0 <= index < 256 or not isinstance(key, str):
        return None
    try:
        decoded = base64.b64decode(key + "=" * (-len(key) % 4), altchars=b"-_", validate=True)
    except (binascii.Error, ValueError):
        return None
    return (room, device, index, key) if len(decoded) == 16 else None


def sent_at(payload: Mapping[str, Any], now: int) -> int:
    """When the sender made the key (ms), so a delayed message stays old; else now."""
    stamp = (payload.get("content") or {}).get("sent_ts")
    return min(stamp, now) if type(stamp) is int and stamp > 0 else now


def key_content(room: str, user: str, device: str, index: int, key: str, sent_ts: int) -> dict:
    """Our key in the form a state-membership Element client reads."""
    member = user + ":" + device
    item = {"index": index, "key": key}
    return {"room_id": room, "member_id": member, "media_key": item, "keys": item,
            "member": {"claimed_device_id": device, "id": member},
            "session": {"application": "m.call", "call_id": "", "scope": "m.room"},
            "sent_ts": sent_ts}


def capture(olm) -> list:
    """Collect (sender, sender_key, payload) of the media keys this client decrypts."""
    found: list = []
    handle = olm._handle_olm_event

    def take(sender, sender_key, payload):
        if payload.get("type") in KEY_TYPES:
            found.append((sender, sender_key, payload))
            return None
        return handle(sender, sender_key, payload)

    olm._handle_olm_event = take
    return found


def record(db, found: list) -> None:
    """Store captured keys beside the room-event keys; the list is emptied."""
    now = int(time.time() * 1000)
    while found:
        sender, sender_key, payload = found.pop(0)
        key = media_key(payload)
        if key is None:
            continue
        room, device, index, material = key
        db.execute("INSERT INTO rtc_keys VALUES (?,?,?,?,?,?,?) ON CONFLICT(room,sender,device,idx) "
                   "DO UPDATE SET key=excluded.key,ts=excluded.ts,sender_key=excluded.sender_key "
                   "WHERE excluded.ts>rtc_keys.ts",
                   (room, sender, device, index, material, sent_at(payload, now), sender_key))


async def send(client, room: str, peer: str, devices, index: int, key: str, transaction_id: str) -> None:
    """Send our media key to the peer's devices that are in the call."""
    from nio import ToDeviceMessage

    wanted = sorted(devices)
    known = lambda: {name: client.device_store[peer].get(name) for name in wanted}
    if not all(known().values()):
        client.olm.add_changed_users({peer})
        await client.keys_query()
    found = {name: device for name, device in known().items() if device}
    missing = [name for name, device in found.items()
               if not client.olm.session_store.get(device.curve25519)]
    if missing:
        await client.keys_claim({peer: missing})
    content = key_content(room, client.user_id, client.device_id, index, key, int(time.time() * 1000))
    delivered = 0
    for name, device in found.items():
        session = client.olm.session_store.get(device.curve25519)
        if not session:
            continue
        sealed = client.olm._olm_encrypt(session, device, ROOM_TYPE, content)
        result = await client.to_device(ToDeviceMessage("m.room.encrypted", peer, name, sealed),
                                        tx_id=transaction_id + "-" + name)
        delivered += not hasattr(result, "status_code")
    if wanted and not delivered:
        raise RuntimeError("Matrix media key delivery to the device not confirmed")
