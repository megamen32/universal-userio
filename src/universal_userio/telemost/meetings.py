"""Owner-scoped durable Telemost jobs over the shared recorder."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import threading
import time
import uuid

from . import meeting_url
from ..recording import SharedRecorder
from ..rust_core_binding import configured_read_evaluator, evaluate_result
from ..telemost_recorder_config import recorder_mode

ROOT = Path("/var/lib/universal-userio/telemost")
REMOTE = "/home/roomhacker/.local/share/userio-telemost"
TERMINAL = {"recorded", "no_audio", "failed", "cancelled", "expired", "unknown"}
LIVE_POLL_SECONDS = 15


class Meetings(SharedRecorder):
    route_id = "telemost"
    source = "telemost"
    sender_name = "Телемост"

    def __init__(self, service, root=ROOT):
        super().__init__(service, root)

    def _recording_destination(self, record):
        # The worker does not own the backend route/account or identity binding.
        return {"account_ref": "telemost", "provider": "telemost",
                "display_name": "Яндекс Телемост",
                "credential_ref": "telemost:guest-recorder",
                "route_id": "telemost", "title": "Встреча Телемоста"}

    def _completion_note(self, record):
        return "\nОткрыть аудио: /telemost?id=" + record["id"]

    def _command(self):
        mode = recorder_mode(os.environ)
        if mode is None:
            raise RuntimeError("Telemost recorder not configured")
        if mode == "local":
            import sys
            return [sys.executable, "-m", "universal_userio.telemost.client"]
        host = os.environ["USERIO_TELEMOST_SSH_HOST"]
        return [
            "runuser", "-u", "roomhacker", "--", "ssh", "-o", "BatchMode=yes",
            "-o", "ConnectTimeout=5", "roomhacker@" + host, "env",
            "PYTHONPATH=" + REMOTE + "/source", REMOTE + "/venv/bin/python",
            "-m", "universal_userio.telemost.client",
        ]

    def _remote(self, payload, output=None):
        if output is not None:
            result = subprocess.run(
                self._command(), input=json.dumps(payload).encode(),
                stdout=output, stderr=subprocess.PIPE, timeout=180,
            )
            if result.returncode:
                raise RuntimeError("Telemost worker unavailable")
            return None
        result = subprocess.run(
            self._command(), input=json.dumps(payload).encode(),
            capture_output=True, timeout=25,
        )
        if result.returncode or len(result.stdout) > 1024 * 1024:
            raise RuntimeError("Telemost worker unavailable")
        return json.loads(result.stdout)

    @staticmethod
    def _match(record, expected):
        keys = ("id", "owner", "request_id", "url", "max_seconds")
        if not isinstance(record, dict) or any(
            record.get(key) != expected.get(key) for key in keys
        ):
            raise ValueError("meeting receipt binding mismatch")
        return record

    def _lookup(self, record):
        reply=self._remote({'op':'lookup','id':record['id'],'owner':record['owner']})
        if (not isinstance(reply,dict) or reply.get('id')!=record['id']
                or reply.get('owner')!=record['owner']):
            raise RuntimeError('meeting lookup binding mismatch')
        if reply.get('found') is True:
            return self._merge_watch_receipt(record,reply.get('meeting'))
        if reply.get('found') is False and 'meeting' not in reply:
            return None
        raise RuntimeError('invalid meeting lookup receipt')

    def _submit(self, record):
        # Only a typed absence from the authoritative worker permits a
        # second submission. The worker's deterministic id fences duplicates.
        for attempt in range(2):
            try:
                submitted=self._remote(dict(record,op='start',confirm=True))
            except Exception:
                recovered=self._lookup(record)
                if recovered is not None:return recovered
                if attempt==0:continue
                raise
            self._match(submitted,record)
            try:
                current=self._remote({'op':'get','id':record['id'],'owner':record['owner']})
            except Exception:
                # The same-id lookup already merges backend-owned state.
                return self._match(self._lookup(record),record)
            return self._merge_watch_receipt(record,current)
        raise RuntimeError('meeting submission not reconciled')

    def get(self, identity, owner):
        identity = str(uuid.UUID(identity))
        record = json.loads((self.root / identity / "meeting.json").read_text())
        if record["owner"] != owner:
            raise KeyError("meeting not found")
        return record

    def list(self, owner):
        if not self.root.exists():
            return []
        records = []
        for path in self.root.glob("*/meeting.json"):
            record = json.loads(path.read_text())
            if record["owner"] == owner:
                records.append(record)
        # The existing loader/owner boundary above remains authoritative.
        # Only the admitted numeric ordering keys cross the pure core ABI;
        # original records (including all opaque fields) remain in Python.
        evaluator=configured_read_evaluator()
        if evaluator is None:
            return sorted(records, key=lambda item: item["started_at"], reverse=True)[:50]
        result=evaluate_result(evaluator,'telemost.order_metadata_times',
                               {'started_at':[r['started_at'] for r in records]})
        indices=result.get('indices') if type(result) is dict else None
        if (type(result) is not dict or set(result)!={'indices'} or type(indices) is not list
                or len(indices)!=min(len(records),50)
                or any(type(i) is not int or i<0 or i>=len(records) for i in indices)
                or len(set(indices))!=len(indices)):
            raise ValueError('invalid_core_response')
        return [records[i] for i in indices]

    def start(self,*,user_id,url,request_id,max_seconds=3600,confirm=None):
        # Ignore the former flag from cached HTTP clients; the explicit call authorizes entry.
        url=meeting_url(url)
        if (not isinstance(request_id,str) or not 16<=len(request_id)<=128
            or type(max_seconds) is not int or not 30<=max_seconds<=7200):
            raise ValueError('invalid meeting bounds')
        self._command()
        identity=str(uuid.uuid5(uuid.NAMESPACE_URL,'userio:telemost:'+user_id+':'+request_id))
        with self.lock:
            if (self.root/identity/'meeting.json').exists():
                record=self.get(identity,user_id)
                if (record['url'],record['max_seconds'])!=(url,max_seconds):raise ValueError('request ID already used')
                if record['status'] not in {'submitting','unknown'}:return record
                # Resume reconciliation by the original ID, not a fresh join.
                recovered=self._lookup(record)
                if recovered is not None:
                    record=recovered
                elif record.get('status')=='submitting' or record.get('submission_pending') is True:
                    record=self._submit(record)
                else:
                    raise RuntimeError('previous meeting receipt not found')
            else:
                record={'id':identity,'owner':user_id,'url':url,'request_id':request_id,'max_seconds':max_seconds,
                        'status':'submitting','started_at':time.time(),'tracks':[], 'mic_enabled':False,'camera_enabled':False,
                        'chat_supported':False,'submission_pending':True}
                self._save(record)
                try:record=self._submit(record)
                except Exception:
                    record['status']='unknown';self._save(record);raise
            self._save(record)
            if identity not in self.active:
                self.active.add(identity)
                threading.Thread(target=self._watch,args=(identity,user_id),daemon=True,name='telemost-status').start()
            return record

    @staticmethod
    def _stop_receipt_facts(current):
        status=current.get('status')
        if type(status) is not str or status not in TERMINAL|{'accepted','waiting','recording','finalizing'}:
            raise ValueError('invalid meeting stop receipt status')
        if 'stop_requested' not in current:marker='missing'
        elif current['stop_requested'] is True:marker='requested'
        elif current['stop_requested'] is False:marker='not_requested'
        else:raise ValueError('invalid meeting stop receipt marker')
        return marker,status

    def _stop_receipt_decision(self,current,acknowledged):
        marker,status=self._stop_receipt_facts(current)
        verified=marker=='requested' or status in TERMINAL-{'unknown'}
        legacy=acknowledged and marker=='missing'
        retry=marker=='not_requested' and status in {'accepted','waiting','recording','finalizing'}
        evaluator=configured_read_evaluator()
        if evaluator is None:
            # Explicit Python rollback only (REMOVE_AFTER 2027-03-14).
            return 'verified' if verified else 'legacy_ack' if legacy else 'retry' if retry else 'unverified'
        result=evaluate_result(evaluator,'telemost.plan_stop_receipt',
                               {'acknowledged':acknowledged,'marker':marker,'status':status})
        decision=result.get('decision') if type(result) is dict else None
        if (type(result) is not dict or set(result)!={'decision'} or type(decision) is not str
                or decision not in ('verified','legacy_ack','retry','unverified')
                or (decision=='verified' and not verified)
                or (decision=='legacy_ack' and (not legacy or verified))
                or (decision=='retry' and (not retry or verified or legacy))):
            raise ValueError('invalid_core_response')
        return decision

    def stop(self,identity,owner):
        identity=str(uuid.UUID(identity))
        record=self.get(identity,owner)
        if type(record) is not dict or record.get('id')!=identity or record.get('owner')!=owner:
            raise ValueError('meeting stop receipt binding mismatch')
        payload={'op':'stop','id':identity,'owner':owner}
        # A stop is accepted only after reading the durable worker record.
        for attempt in range(2):
            acknowledged=False
            invalid_ack=False
            try:
                reply=self._remote(payload)
            except Exception:
                pass # unknown delivery; a matching GET may settle it
            else:
                try:
                    self._match(reply,record)
                    self._stop_receipt_facts(reply)
                except (ValueError,TypeError):
                    invalid_ack=True
                else:
                    acknowledged=True
            current=self._match(self._remote(dict(payload,op='get')),record)
            decision=self._stop_receipt_decision(current,acknowledged)
            if decision in {'verified','legacy_ack'}:
                return current
            # Explicit false on the same active meeting can authorize one
            # repeat after a lost response, never after a malformed/foreign ACK.
            if decision!='retry' or invalid_ack:
                break
        raise RuntimeError('meeting stop not verified')

    def _pending(self, record, track, offset):
        result = subprocess.run(
            self._command(),
            input=json.dumps({
                "op": "pending", "id": record["id"], "owner": record["owner"],
                "index": track["index"], "offset": offset,
            }).encode(),
            capture_output=True, timeout=60,
        )
        if result.returncode:
            raise RuntimeError("Telemost worker unavailable")
        return result.stdout

    def _audio_to_file(self, record, track, output):
        self._remote({
            "op": "audio", "id": record["id"], "owner": record["owner"],
            "index": track["index"],
        }, output)

    @staticmethod
    def _watch_track_keys(record):
        # The recorder creates at most eight numbered track-N.wav slots. Read
        # only their nonsecret identifiers, never transcript or media payloads.
        tracks=record.get('tracks')
        if type(tracks) is not list or len(tracks)>8:raise ValueError('invalid meeting track inventory')
        keys=[]
        for track in tracks:
            if type(track) is not dict:raise ValueError('invalid meeting track inventory')
            index,filename=track.get('index'),track.get('filename')
            if type(index) is not int or not 1<=index<=8 or filename!=f'track-{index}.wav':
                raise ValueError('invalid meeting track identity')
            keys.append({'index':index,'filename':filename})
        if len({key['index'] for key in keys})!=len(keys):raise ValueError('duplicate meeting track')
        return keys

    def _merge_watch_receipt(self,previous,observed):
        observed=self._match(observed,previous)
        status=observed.get('status')
        if type(status) is not str or status not in TERMINAL|{'accepted','waiting','recording','finalizing'}:
            raise ValueError('invalid meeting worker status')
        old_keys=self._watch_track_keys(previous)
        new_keys=self._watch_track_keys(observed)
        evaluator=configured_read_evaluator()
        if evaluator is None:
            # Explicit Python rollback only (REMOVE_AFTER 2027-03-14).
            indices=[old_keys.index(key) if key in old_keys else None for key in new_keys]
        else:
            result=evaluate_result(evaluator,'telemost.plan_watch_tracks',
                                   {'previous':old_keys,'current':new_keys})
            indices=result.get('previous_indices') if type(result) is dict else None
            if type(result) is not dict or set(result)!={'previous_indices'}:
                raise ValueError('invalid_core_response')
        if type(indices) is not list or len(indices)!=len(new_keys):
            raise ValueError('invalid meeting track plan')
        matched=[]
        for key,index in zip(new_keys,indices):
            if index is None:
                if key in old_keys:raise ValueError('invalid meeting track plan')
            elif type(index) is not int or not 0<=index<len(old_keys) or old_keys[index]!=key:
                raise ValueError('invalid meeting track plan')
            else:matched.append(index)
        if sorted(matched)!=list(range(len(old_keys))):
            raise ValueError('meeting track inventory lost')

        # The worker owns transport metadata, not our durable ASR cursor,
        # transcript, archive or chat binding. Never trust a worker copy of
        # those backend-only fields, even if the worker adds one later.
        local_fields=('pending_offset','transcripts','live_transcription_status',
                      'live_transcription_error','archived','transcription_status','transcription_error')
        merged=dict(observed)
        merged.pop('conversation_id',None)
        merged.pop('processing_error',None)
        if 'conversation_id' in previous:merged['conversation_id']=previous['conversation_id']
        tracks=[]
        for remote,index in zip(observed['tracks'],indices):
            track={key:value for key,value in remote.items() if key not in local_fields}
            if index is not None:
                retained=previous['tracks'][index]
                track.update({key:retained[key] for key in local_fields if key in retained})
            tracks.append(track)
        merged['tracks']=tracks
        return merged

    def _watch(self,identity,owner):
        record=None
        try:
            local=self.get(identity,owner)
            if type(local) is not dict or local.get('id')!=identity or local.get('owner')!=owner:
                raise ValueError('meeting watcher binding mismatch')
            record=local
            deadline=time.monotonic()+record['max_seconds']+60
            last=''
            while time.monotonic()<deadline:
                record=self._merge_watch_receipt(record,self._remote({'op':'get','id':identity,'owner':owner}))
                if record['status']!=last:
                    last=record['status']
                    self._emit(record,{'waiting':'Ожидаю допуска организатора встречи.',
                        'recording':'Запись встречи начата. Микрофон и камера выключены. Расшифровка появится в чате по ходу разговора.',
                        'failed':'Не удалось подключиться к Телемосту. Автоматический повтор не выполняется.'}.get(last,'Состояние встречи: '+last),'status-'+last)
                self._save(record)
                if last in TERMINAL:break
                if last=='recording':self._transcribe_live(record)
                time.sleep(LIVE_POLL_SECONDS)
            else:raise TimeoutError('meeting status deadline')
            if record['status'] in {'recorded','failed'}:
                self._archive(record)
        except Exception as error:
            if record is not None:
                status=record.get('status')
                record.update(status=status if type(status) is str and status in TERMINAL else 'unknown',
                              processing_error=type(error).__name__)
        finally:
            try:
                if record is not None:self._save(record)
            finally:
                with self.lock:self.active.discard(identity)

    def audio(self, identity, owner, index):
        record = self.get(identity, owner)
        track = next(
            item for item in record["tracks"]
            if item["index"] == index and item.get("archived")
        )
        return self.root / record["id"] / track["filename"]


def meetings_for(service):
    if not hasattr(service, "_telemost_meetings"):
        service._telemost_meetings = Meetings(service)
    return service._telemost_meetings
