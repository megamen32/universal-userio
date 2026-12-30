"""Owner-scoped durable Telemost jobs and automatic archive/transcription."""
from __future__ import annotations
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import threading
import time
import uuid
import wave
from . import meeting_url
from ..recording import SharedRecorder

ROOT=Path('/var/lib/universal-userio/telemost')
REMOTE='/home/roomhacker/.local/share/userio-telemost'
TERMINAL={'recorded','no_audio','failed','cancelled','expired','unknown'}
BYTES_PER_SECOND=16000*2
LIVE_POLL_SECONDS=15
LIVE_MIN_SECONDS=45
LIVE_CHUNK_SECONDS=120
ARCHIVE_CHUNK_SECONDS=120


class Meetings(SharedRecorder):
    route_id = 'telemost'
    source = 'telemost'
    sender_name = 'Телемост'

    def __init__(self,service,root=ROOT):
        super().__init__(service, root)

    def _command(self):
        if os.environ.get('USERIO_TELEMOST_LOCAL')=='1':
            import sys
            return [sys.executable,'-m','universal_userio.telemost.client']
        host=os.environ.get('USERIO_TELEMOST_SSH_HOST','')
        if host not in {'192.168.2.5','192.168.2.75'}:raise RuntimeError('Telemost recorder not configured')
        return ['runuser','-u','roomhacker','--','ssh','-o','BatchMode=yes','-o','ConnectTimeout=5',
                'roomhacker@'+host,'env','PYTHONPATH='+REMOTE+'/source',REMOTE+'/venv/bin/python',
                '-m','universal_userio.telemost.client']

    def _remote(self,payload,output=None):
        if output is not None:
            result=subprocess.run(self._command(),input=json.dumps(payload).encode(),stdout=output,
                                  stderr=subprocess.PIPE,timeout=180)
            if result.returncode:raise RuntimeError('Telemost worker unavailable')
            return None
        result=subprocess.run(self._command(),input=json.dumps(payload).encode(),capture_output=True,timeout=25)
        if result.returncode or len(result.stdout)>1024*1024:raise RuntimeError('Telemost worker unavailable')
        return json.loads(result.stdout)

    def get(self,identity,owner):
        identity=str(uuid.UUID(identity))
        record=json.loads((self.root/identity/'meeting.json').read_text())
        if record['owner']!=owner:raise KeyError('meeting not found')
        return record

    def list(self,owner):
        if not self.root.exists():return []
        records=[]
        for path in self.root.glob('*/meeting.json'):
            record=json.loads(path.read_text())
            if record['owner']==owner:records.append(record)
        return sorted(records,key=lambda r:r['started_at'],reverse=True)[:50]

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
                previous=self.get(identity,user_id)
                if (previous['url'],previous['max_seconds'])!=(url,max_seconds):raise ValueError('request ID already used')
                return previous
            record={'id':identity,'owner':user_id,'url':url,'request_id':request_id,'max_seconds':max_seconds,
                    'status':'submitting','started_at':time.time(),'tracks':[], 'mic_enabled':False,'camera_enabled':False,
                    'chat_supported':False}
            # Persist before remote submission. A lost response is not safe to rejoin.
            self._save(record)
            # Legacy worker transport field, supplied by the explicit authorized start call.
            try:record=self._remote(dict(record,op='start',confirm=True))
            except Exception:
                record['status']='unknown';self._save(record);raise
            self._save(record)
            self.active.add(identity)
            threading.Thread(target=self._watch,args=(identity,user_id),daemon=True,name='telemost-status').start()
            return record

    def stop(self,identity,owner):
        record=self.get(identity,owner)
        self._remote({'op':'stop','id':record['id'],'owner':owner})
        return record

    def _pending(self,record,track,offset):
        result=subprocess.run(
            self._command(),
            input=json.dumps({'op':'pending','id':record['id'],
                'owner':record['owner'],'index':track['index'],'offset':offset}).encode(),
            capture_output=True, timeout=60)
        if result.returncode:
            raise RuntimeError('Telemost worker unavailable')
        return result.stdout

    def _audio_to_file(self,record,track,output):
        self._remote({'op':'audio','id':record['id'],'owner':record['owner'],
                      'index':track['index']}, output)

    def _watch(self,identity,owner):
        record=self.get(identity,owner)
        try:
            deadline=time.monotonic()+record['max_seconds']+60
            last=''
            while time.monotonic()<deadline:
                record=self._remote({'op':'get','id':identity,'owner':owner})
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
            record.update(status='unknown' if record.get('status') not in TERMINAL else record['status'],
                          processing_error=type(error).__name__)
        finally:
            self._save(record)
            with self.lock:self.active.discard(identity)

    def audio(self,identity,owner,index):
        record=self.get(identity,owner)
        track=next(t for t in record['tracks'] if t['index']==index and t.get('archived'))
        return self.root/record['id']/track['filename']

def meetings_for(service):
    if not hasattr(service,'_telemost_meetings'):service._telemost_meetings=Meetings(service)
    return service._telemost_meetings
