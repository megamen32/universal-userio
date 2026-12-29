"""Explicit, bounded repair of completed incoming Matrix recordings.

Never contact Matrix, import files, re-answer a call or infer a call-ended
receipt. The exact closed native archive and an existing owned room are
evidence for a neutral recording-available event, independent of import age.
"""
from __future__ import annotations

import argparse
from datetime import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import stat
import uuid

from .contracts import InboxMessage
from .contact_keys import peer_conversation_key
from .rust_core_binding import store_read_evaluator
from .agentcall_archive_ingress import FILES, MAX_CALL_BYTES
from .call_audio import validate_completed_recording, recorded_track_bytes

PREFIX = "matrix_archive_history_v1:"
EVENT_PREFIX = "matrixcall-archive-"
BODY = "Запись входящего звонка Matrix"
MAX_EXPLICIT_CALLS = 100


def _pairs(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError("duplicate evidence key")
        result[key] = value
    return result


def _read(path, limit):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as f:
        before = os.fstat(f.fileno())
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= limit:
            raise ValueError("invalid evidence size")
        raw = f.read(limit + 1)
        after = os.fstat(f.fileno())
        if (len(raw) != before.st_size or before.st_size != after.st_size
                or before.st_mtime_ns != after.st_mtime_ns):
            raise ValueError("evidence changed")
    return raw


def _member_hash(path, limit):
    """Stream bounded archive evidence, including the WAV contents."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as f:
        before = os.fstat(f.fileno())
        if not stat.S_ISREG(before.st_mode) or not 0 <= before.st_size <= limit:
            raise ValueError("invalid archive member")
        digest = hashlib.sha256()
        total = 0
        while chunk := f.read(1024 * 1024):
            total += len(chunk)
            if total > before.st_size:
                raise ValueError("archive member grew")
            digest.update(chunk)
        after = os.fstat(f.fileno())
        named = path.lstat()
        def stamp(meta):
            return meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns
        if total != before.st_size or stamp(before) != stamp(after) or stamp(after) != stamp(named):
            raise ValueError("archive member changed")
        return total, digest.hexdigest()


def _json(raw):
    value = json.loads(raw, object_pairs_hook=_pairs)
    if not isinstance(value, dict):
        raise ValueError("invalid evidence object")
    return value


def _timestamp(value):
    if not isinstance(value, str):
        raise ValueError("missing source timestamp")
    dt = datetime.fromisoformat(value)
    if dt.tzinfo is None:
        raise ValueError("source timestamp needs timezone")
    number = dt.timestamp()
    if not math.isfinite(number) or number <= 0:
        raise ValueError("invalid source timestamp")
    return number


def _identity(value, prefix):
    return (isinstance(value, str) and value.startswith(prefix)
            and len(prefix) < len(value) <= 512
            and value == value.strip() and not any(ord(c) <= 32 or ord(c) == 127 for c in value))


def _evidence(archive, call_id):
    if not isinstance(call_id, str) or str(uuid.UUID(call_id)) != call_id:
        raise ValueError("noncanonical call ID")
    root = Path(archive)
    if root.is_symlink() or not root.is_dir():
        raise ValueError("invalid archive root")
    folder = root / call_id
    if folder.is_symlink() or not folder.is_dir() or (folder / "reserve-source.json").exists() or (folder / "reserve-source.json").is_symlink():
        raise ValueError("not a native archive")
    manifest_raw = _read(folder/"manifest.json", 65536)
    transcript_raw = _read(folder/"transcript.json", 131072)
    job_raw = _read(folder/"transcription-job.json", 131072)
    manifest, transcript = _json(manifest_raw), _json(transcript_raw)
    job = _json(job_raw)
    peer = manifest.get("peerFields")
    if not isinstance(peer, dict):
        raise ValueError("missing exact archive peer")
    account, room = peer.get("accountRef"), peer.get("peerRef")
    if (manifest.get("callId") != call_id or manifest.get("direction") != "incoming"
            or manifest.get("complete") is not True or manifest.get("state") != "complete"
            or manifest.get("recordingFailure") not in (None, "")
            or transcript.get("callId") != call_id or not isinstance(transcript.get("tracks"), dict)
            or job.get("callId") != call_id or job.get("status") != "COMPLETE"
            or not _identity(account, "matrix:") or not _identity(room, "!")
            or ":" not in room or not room.split(":",1)[0][1:] or not room.split(":",1)[1]):
        raise ValueError("not a complete incoming Matrix recording")
    started, finished = _timestamp(manifest.get("startedAt")), _timestamp(manifest.get("finishedAt"))
    if finished < started:
        raise ValueError("recording timestamps reversed")
    conv = {"source":account,"account_ref":account,"peer_id":room,"id":"archive-proof"}
    message = {"source":account,"conversation_id":conv["id"],"sender":call_id,"message_id":EVENT_PREFIX+call_id}
    if (not validate_completed_recording(conv,message,root)
            or not all(recorded_track_bytes(call_id,track,root) > 0 for track in ("caller","assistant"))):
        raise ValueError("completed audio not verified")
    file_hashes = {}
    actual_bytes = 0
    for name in sorted(FILES):
        bound = 256 * 1024**2 if name.endswith(".wav") else 131072
        size, digest = _member_hash(folder/name, bound)
        actual_bytes += size
        file_hashes[name] = digest
    if not 0 < actual_bytes <= MAX_CALL_BYTES:
        raise ValueError("archive byte budget exceeded")
    for name, raw in (("manifest.json",manifest_raw),("transcript.json",transcript_raw),("transcription-job.json",job_raw)):
        if file_hashes[name] != hashlib.sha256(raw).hexdigest():
            raise ValueError("archive metadata changed during verification")
    fingerprint = hashlib.sha256(json.dumps(file_hashes,sort_keys=True,separators=(",",":")).encode()).hexdigest()
    return {"schema":"matrix-archived-recording-v2","call_id":call_id,"account_ref":account,
            "peer_ref":room,"message_id":EVENT_PREFIX+call_id,"started_at":manifest["startedAt"],
            "finished_at":manifest["finishedAt"],"fingerprint":fingerprint,
            "manifest_sha256":file_hashes["manifest.json"],"transcript_sha256":file_hashes["transcript.json"],
            "file_sha256":file_hashes}, started


def _same_binding(stored, binding):
    try:
        old = _json(stored)
    except (ValueError,TypeError):
        return False
    if old.get("schema") == "matrix-imported-recording-v1":
        fingerprint = old.get("fingerprint")
        if not isinstance(fingerprint,str) or re.fullmatch(r"[0-9a-f]{64}",fingerprint) is None:
            return False
        legacy = {key:value for key,value in binding.items() if key != "file_sha256"}
        legacy.update(schema="matrix-imported-recording-v1",fingerprint=fingerprint)
        return old == legacy
    return old == binding


def _plan(db, evidence, when, *, evaluator):
    account, room, call_id = evidence["account_ref"],evidence["peer_ref"],evidence["call_id"]
    accounts = db.execute("SELECT user_id,provider,enabled,can_read FROM provider_accounts WHERE id=?",
                          (account,)).fetchall()
    if len(accounts) != 1 or accounts[0]["provider"] != "matrix" or not accounts[0]["enabled"] or not accounts[0]["can_read"]:
        return "skipped_account_unproven", None, None
    user = accounts[0]["user_id"]
    rooms = db.execute("""SELECT id,conversation_key,sender,updated_at FROM conversations
        WHERE user_id=? AND source=? AND account_ref=? AND peer_id=?""",(user,account,account,room)).fetchall()
    key = peer_conversation_key(account,account,room,call_id,evaluator=evaluator)
    if len(rooms) != 1 or rooms[0]["conversation_key"] != key:
        return "skipped_room_unproven",None,None
    conversation = rooms[0]
    binding = {**evidence,"user_id":user,"conversation_id":conversation["id"]}
    receipt = db.execute("SELECT value FROM settings WHERE key=?",(PREFIX+call_id,)).fetchone()
    # A phone-owned archive UUID is never repurposed by this repair.
    from .agentcall_archive_ownership import PREFIX as PHONE_PREFIX
    if db.execute("SELECT 1 FROM settings WHERE key=?",(PHONE_PREFIX+call_id,)).fetchone():
        return "skipped_other_archive_binding",None,None
    exact = db.execute("""SELECT sender,body,direction,received_at,conversation_id,deleted_at FROM messages
        WHERE user_id=? AND source=? AND message_id=?""",(user,account,evidence["message_id"])).fetchone()
    if receipt is not None:
        if (_same_binding(receipt[0],binding) and exact is not None and exact["deleted_at"] is None
                and exact["sender"] == call_id and exact["body"] == BODY and exact["direction"] == "system"
                and exact["received_at"] == when and exact["conversation_id"] == conversation["id"]):
            return "already_projected",None,None
        return "skipped_receipt_or_event_collision",None,None
    if exact is not None:
        return "skipped_event_collision",None,None
    # Preserve any older genuine or tombstoned event for this exact UUID,
    # rather than interpreting a second historical status as another call.
    if db.execute("SELECT 1 FROM messages WHERE user_id=? AND source=? AND sender=? LIMIT 1",
                  (user,account,call_id)).fetchone():
        return "skipped_existing_call_event",None,None
    return "ready",binding,conversation


def project_imported_archive(store, *, archive, call_id, checkpoint=None, apply=False):
    """An explicit single UUID; no discovery, provider call, or new grant.

    The deprecated checkpoint argument is accepted for existing callers but
    does not establish or restrict the historical recording association.
    """
    try:
        evidence, when = _evidence(archive,call_id)
    except (OSError,ValueError,KeyError,TypeError,AttributeError,EOFError,RecursionError,OverflowError):
        return "skipped_archive_unproven"
    with store._lock:
        db = store._connection
        evaluator = store_read_evaluator(store)
        if db.in_transaction:
            return "skipped_transaction_busy"
        try:
            if apply:
                db.execute("BEGIN IMMEDIATE")
            status,binding,conversation = _plan(db,evidence,when,evaluator=evaluator)
            if status != "ready":
                return status
            account,room,user = binding["account_ref"],binding["peer_ref"],binding["user_id"]
            message = InboxMessage(account,binding["message_id"],call_id,BODY,when,
                peer_id=room,direction="system",conversation_kind="unknown",reconciliation=True)
            policy = store.policy_for(message,fallback_route_id="matrix-read-only",user_id=user)
            if not store.route_allowed(user_id=user,source=account,route_id=policy.route_id):
                return "skipped_route_denied"
            if not apply:
                return "ready"
            db.execute("INSERT INTO settings(key,value) VALUES (?,?)",
                (PREFIX+call_id,json.dumps(binding,sort_keys=True,separators=(",",":"))))
            inserted=store.ingest(message,conversation_id=conversation["id"],policy=policy,
                user_id=user,conversation_key=conversation["conversation_key"],account_ref=account,
                passive=True,_in_transaction=True)
            # Historical insertion must not turn the archive UUID into the
            # conversation's current participant or make an old call appear new.
            db.execute("UPDATE conversations SET sender=?,updated_at=? WHERE user_id=? AND id=?",
                       (conversation["sender"],max(conversation["updated_at"],when),user,conversation["id"]))
            # The file-side proof was obtained before taking the writer fence.
            # Revalidate inside our own transaction before committing the event;
            # a competing archive replacement must not mint an association.
            current, current_when = _evidence(archive,call_id)
            if (current != evidence or current_when != when or not inserted
                    or _plan(db,evidence,when,evaluator=evaluator)[0] != "already_projected"):
                raise ValueError("archive history readback failed")
            db.commit()
            return "projected"
        except (sqlite3.Error,OSError,ValueError,TypeError,KeyError,AttributeError,EOFError,RecursionError,OverflowError):
            return "skipped_projection_failed"
        finally:
            if apply and db.in_transaction:
                db.rollback()


def verified_history_binding(conversation, message, *, user_id, store, root):
    """No legacy read grant for a historical archive event without its binding."""
    if store is None or not user_id:
        return False
    call_id = str(message.get("sender",""))
    if message.get("message_id") != EVENT_PREFIX+call_id or message.get("direction") != "system" or message.get("body") != BODY:
        return False
    try:
        binding = _json(store._connection.execute("SELECT value FROM settings WHERE key=?",(PREFIX+call_id,)).fetchone()[0])
        if (binding.get("schema") not in ("matrix-imported-recording-v1","matrix-archived-recording-v2")
                or binding.get("user_id") != user_id or binding.get("call_id") != call_id
                or binding.get("account_ref") != conversation.get("account_ref")
                or binding.get("peer_ref") != conversation.get("peer_id")
                or binding.get("conversation_id") != conversation.get("id")
                or binding.get("message_id") != message.get("message_id")):
            return False
        folder = Path(root)/call_id
        return all(hashlib.sha256(_read(folder/name,limit)).hexdigest()==binding.get(key)
            for name,limit,key in (("manifest.json",65536,"manifest_sha256"),("transcript.json",131072,"transcript_sha256")))
    except (OSError,ValueError,TypeError,KeyError,sqlite3.Error):
        return False


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--database",type=Path,required=True)
    parser.add_argument("--archive",type=Path,required=True)
    parser.add_argument("--checkpoint",type=Path,help="deprecated compatibility option; archive proof is independent of import history")
    parser.add_argument("--call-id",action="append",required=True)
    parser.add_argument("--apply",action="store_true",help="write only the explicitly listed verified events; default is read-only evidence review")
    args=parser.parse_args()
    if len(args.call_id)>MAX_EXPLICIT_CALLS or len(set(args.call_id))!=len(args.call_id):
        parser.error("provide at most 100 distinct exact call UUIDs")
    if args.database.is_symlink() or not args.database.is_file():
        parser.error("existing database file required")
    try:
        if any(str(uuid.UUID(call_id)) != call_id for call_id in args.call_id):
            raise ValueError("noncanonical UUID")
    except (OSError,ValueError,TypeError,RecursionError):
        parser.error("exact call UUIDs required")
    # Select the same documented runtime mode once, before either opening the
    # write store (which runs migrations) or the read-only review handle.
    from .rust_core_binding import configured_read_evaluator
    evaluator = configured_read_evaluator()
    if args.apply:
        from .store import SQLiteUserIOStore
        store=SQLiteUserIOStore(args.database)
        store._core_read_evaluator = evaluator
        try:
            for call_id in args.call_id:
                print(json.dumps({"call_id":call_id,"status":project_imported_archive(store,archive=args.archive,
                    call_id=call_id,apply=True)}))
        finally:
            store.close()
    else:
        # Opening the ordinary Store runs migrations. Dry-run MUST use a
        # read-only SQLite handle instead; it does not evaluate write policy.
        with sqlite3.connect(args.database.resolve().as_uri()+"?mode=ro",uri=True) as db:
            db.row_factory=sqlite3.Row
            for call_id in args.call_id:
                evidence = None
                try:
                    evidence,when=_evidence(args.archive,call_id)
                    status=_plan(db,evidence,when,evaluator=evaluator)[0]
                    if status=="ready": status="ready_for_apply_policy_check"
                except (OSError,ValueError,TypeError,KeyError,AttributeError,sqlite3.Error,EOFError,RecursionError,OverflowError):
                    status="skipped_archive_unproven"
                result={"call_id":call_id,"status":status}
                if status=="ready_for_apply_policy_check" and evidence is not None:
                    result["fingerprint"]=evidence["fingerprint"]
                print(json.dumps(result))


if __name__=="__main__":
    main()
