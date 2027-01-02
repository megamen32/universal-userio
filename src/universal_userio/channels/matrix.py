"""Matrix provider reader with no UserIO store/UI/MCP dependency."""
from __future__ import annotations
import hashlib, json, logging, os, signal, threading, time, urllib.parse, urllib.request, urllib.error
from dataclasses import dataclass
from typing import Any

class _RejectRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError("Matrix redirects may not forward bearer tokens")


def _matrix_open(request, timeout):
    return urllib.request.build_opener(_RejectRedirect).open(request, timeout=timeout)


class MatrixSender:
    """One canonical UserIO draft, one stable Matrix transaction and receipt."""
    def __init__(self, homeserver: str, token: str, *, native_sender=None):
        self.homeserver, self.token = homeserver.rstrip('/'), token
        self.native_sender = native_sender
        if not self.homeserver or not self.token:
            raise ValueError('Matrix connected account credentials unavailable')

    def send(self, *, room_id: str, body: str, request_id: str) -> str:
        from ..contracts import DeliveryNotSubmittedError
        transaction = 'userio-'+hashlib.sha256(request_id.encode()).hexdigest()[:32]
        if self.native_sender is not None:
            try:
                receipt = self.native_sender(self.homeserver,self.token,room_id,transaction,body)
            except Exception:
                raise RuntimeError('native Matrix delivery outcome unknown') from None
            if (type(receipt) is not dict or set(receipt)!={'room_id','transaction_id','status','event_id'}
                    or receipt['room_id']!=room_id or receipt['transaction_id']!=transaction):
                raise RuntimeError('native Matrix delivery receipt invalid')
            if receipt['status']=='not_submitted' and receipt['event_id'] is None:
                raise DeliveryNotSubmittedError('native Matrix provider rejected before receipt')
            event_id=receipt['event_id']
            if receipt['status']=='sent' and isinstance(event_id,str) and event_id.startswith('$'):
                return 'matrix:'+event_id
            raise RuntimeError('native Matrix delivery outcome unknown')
        # REMOVE_AFTER 2027-03-31: explicit Python runtime rollback.
        room = urllib.parse.quote(room_id, safe='')
        headers = {'Authorization':'Bearer '+self.token, 'Content-Type':'application/json'}
        # This plain-text outbox must never expose a message in an encrypted
        # room. Existing account crypto remains its separate lifecycle owner.
        check = urllib.request.Request(self.homeserver+'/_matrix/client/v3/rooms/'+room+'/state/m.room.encryption',headers=headers)
        try:
            with _matrix_open(check, timeout=15):
                raise DeliveryNotSubmittedError('Encrypted Matrix message delivery is not supported by this text outbox')
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise DeliveryNotSubmittedError('Matrix room encryption check rejected') from None
        request = urllib.request.Request(self.homeserver+'/_matrix/client/v3/rooms/'+room+'/send/m.room.message/'+transaction,
            data=json.dumps({'msgtype':'m.text','body':body},ensure_ascii=False).encode(),headers=headers,method='PUT')
        try:
            with _matrix_open(request, timeout=15) as response:
                result=json.loads(response.read(65537))
        except urllib.error.HTTPError as error:
            if error.code in {401,403,404}:
                raise DeliveryNotSubmittedError('Matrix provider rejected message HTTP'+str(error.code)) from None
            raise
        event_id=result.get('event_id') if isinstance(result,dict) else None
        if not isinstance(event_id,str) or not event_id.startswith('$'):
            raise RuntimeError('Matrix accepted outcome has no provider event id; do not replay')
        return 'matrix:'+event_id


@dataclass(frozen=True, slots=True)
class MatrixMessage:
    room_id: str
    event_id: str
    sender: str
    body: str
    received_at: float = 0.0
    direction: str = "incoming"

class MatrixReader:
    def __init__(self, homeserver:str, token:str, room_ids:tuple[str,...], own_user_id:str, runner:Any=_matrix_open, *, include_own:bool=False, projection_evaluator=None, account_ref=None)->None:
        self.homeserver=homeserver.rstrip('/'); self.token=token; self.room_ids=frozenset(room_ids); self.own_user_id=own_user_id; self.runner=runner; self.include_own=include_own
        self.projection_evaluator=projection_evaluator
        self.account_ref=account_ref
        self._configured_sync_transport = runner is _matrix_open
        if not self.homeserver or not self.token or not self.room_ids or not self.own_user_id: raise ValueError('matrix config incomplete')
    def _gap(self, room_id, start, stop, limit, budget):
        if not isinstance(start,str) or not start:
            raise RuntimeError('limited Matrix timeline has no history token')
        events=[]; seen=set()
        while start:
            if start in seen or budget['calls']>=64 or time.monotonic()>=budget['deadline']:
                raise RuntimeError('Matrix history gap exceeds catch-up budget')
            seen.add(start);budget['calls']+=1
            query={'from':start,'to':stop,'dir':'b','limit':min(100,max(1,limit)),
                   'filter':json.dumps({'types':['m.room.message']},separators=(',',':'))}
            url=self.homeserver+'/_matrix/client/v3/rooms/'+urllib.parse.quote(room_id,safe='')+'/messages?'+urllib.parse.urlencode(query)
            req=urllib.request.Request(url,headers={'Authorization':'Bearer '+self.token})
            with self.runner(req,timeout=min(10,max(0.1,budget['deadline']-time.monotonic()))) as r:
                page=json.loads(r.read())
            chunk=page.get('chunk');end=page.get('end')
            if not isinstance(chunk,list) or (end is not None and not isinstance(end,str)):
                raise RuntimeError('invalid Matrix history page')
            if self.projection_evaluator is not None:
                from ..matrix_yandex_projection import matrix_accept_gap_page
                complete=matrix_accept_gap_page(self.projection_evaluator,limit=limit,
                    received_count=len(events),chunk_count=len(chunk),end=end,stop=stop)
                events.extend(chunk)
                if complete:break
                start=end
                continue
            # REMOVE_AFTER 2027-03-31: keep the exact Python rollback
            # transition until selected native gap-page acceptance is proven.
            events.extend(chunk)
            if len(events)>limit:raise RuntimeError('Matrix history batch exceeds limit')
            if end==stop:break
            # An empty filtered chunk can still have another page. Stop only
            # at the provider's end, preserving the exact previous sync bound.
            start=end
        return list(reversed(events))
    def _native_gap(self, reader, room_id, start, stop, limit, budget):
        remaining=budget['deadline']-time.monotonic()
        prior=budget['calls']
        if not self.account_ref or not isinstance(start,str) or not start or limit<0 or remaining<=0 or prior>=64:
            raise RuntimeError('invalid Matrix history gap scope or budget')
        try:
            receipt=reader(self.homeserver,self.token,self.account_ref,sorted(self.room_ids),
                self.own_user_id,self.include_own,room_id,start,stop,limit,prior,remaining)
        except Exception:
            raise RuntimeError('native Matrix history gap unavailable') from None
        if (type(receipt) is not dict or set(receipt)!={'room_id','stop','events','calls'}
                or receipt['room_id']!=room_id or receipt['stop']!=stop
                or type(receipt['events']) is not list or len(receipt['events'])>limit
                or type(receipt['calls']) is not int or not prior<receipt['calls']<=64):
            raise RuntimeError('invalid Matrix history gap receipt')
        budget['calls']=receipt['calls']
        return receipt['events']
    def poll(self,cursor:str|None,*,limit:int=100,data=None)->tuple[list[MatrixMessage],str]:
        q={'timeout':'0'}
        if cursor: q['since']=cursor
        req=urllib.request.Request(self.homeserver+'/_matrix/client/v3/sync?'+urllib.parse.urlencode(q),headers={'Authorization':'Bearer '+self.token})
        native_sync_selected=False
        if data is None:
            from ..rust_core_binding import native_matrix_sync_reader_for, native_matrix_gap_reader_for
            reader = (native_matrix_sync_reader_for(self.projection_evaluator)
                      if self._configured_sync_transport else None)
            if reader is not None:
                native_sync_selected=True
                try:
                    receipt=reader(self.homeserver,self.token,sorted(self.room_ids),cursor)
                except Exception:
                    raise RuntimeError('native Matrix sync unavailable') from None
                if (type(receipt) is not dict or set(receipt) != {'next_batch','timelines'}
                        or not isinstance(receipt['next_batch'],str)
                        or len(receipt['next_batch'].encode()) > 64 * 1024
                        or not isinstance(receipt['timelines'],list)
                        or (cursor is None and receipt['timelines'])):
                    raise RuntimeError('invalid Matrix sync response')
                joined={}
                for row in receipt['timelines']:
                    if (type(row) is not dict or set(row) != {'room_id','limited','prev_batch','events'}
                            or not isinstance(row['room_id'],str) or not row['room_id']
                            or row['room_id'] in joined
                            or (row['room_id'] not in self.room_ids and '*' not in self.room_ids)
                            or type(row['limited']) is not bool
                            or (row['prev_batch'] is not None and not isinstance(row['prev_batch'],str))
                            or not isinstance(row['events'],list)):
                        raise RuntimeError('invalid Matrix sync response')
                    joined[row['room_id']]={'timeline':{'limited':row['limited'],
                        'prev_batch':row['prev_batch'],'events':row['events']}}
                data={'next_batch':receipt['next_batch'],'rooms':{'join':joined}}
            else:
                # REMOVE_AFTER 2027-03-31: explicit Python runtime GET rollback.
                with self.runner(req,timeout=30) as r: data=json.loads(r.read())
        nxt=data.get('next_batch'); rooms=data.get('rooms',{}).get('join',{})
        if not isinstance(nxt,str) or not isinstance(rooms,dict): raise RuntimeError('invalid Matrix sync response')
        if cursor is None: return [],nxt
        out=[];native_consumed=0;duplicate_events=0;budget={'calls':0,'deadline':time.monotonic()+45}
        for room_id,room in rooms.items():
            if (room_id not in self.room_ids and '*' not in self.room_ids) or not isinstance(room,dict): continue
            timeline=room.get('timeline',{})
            # The initial join snapshot can be limited to recent events; this
            # is fine for a new connection. Never silently skip later gaps.
            events=timeline.get('events',[])
            if timeline.get('limited') is True and cursor:
                used=native_consumed if self.projection_evaluator is not None else len(out)
                if native_sync_selected:
                    gap_reader=native_matrix_gap_reader_for(self.projection_evaluator)
                    if gap_reader is None:
                        raise RuntimeError('native Matrix gap companion unavailable')
                    gap=self._native_gap(gap_reader,room_id,timeline.get('prev_batch'),cursor,limit-used,budget)
                else:
                    # REMOVE_AFTER 2027-03-31: explicit Python / crypto data rollback.
                    gap=self._gap(room_id,timeline.get('prev_batch'),cursor,limit-used,budget)
                events=gap+events
            if self.projection_evaluator is not None:
                from ..matrix_yandex_projection import matrix_project_room
                rows,consumed,duplicates=matrix_project_room(self.projection_evaluator,room_id=room_id,events=events,
                    own_sender=self.own_user_id,include_own=self.include_own,limit=limit-native_consumed)
                duplicate_events += duplicates
                native_consumed += consumed
                out.extend(MatrixMessage(**row) for row in rows)
                continue
            seen=set()
            for ev in events:
                if not isinstance(ev,dict):continue
                event_id=ev.get('event_id')
                if event_id and event_id in seen:
                    duplicate_events += 1
                    continue
                if event_id:seen.add(event_id)
                if not isinstance(ev,dict) or ev.get('type')!='m.room.message' or (ev.get('sender')==self.own_user_id and not self.include_own): continue
                timestamp=float(ev.get('origin_server_ts') or 0) / 1000
                direction="outgoing" if ev.get('sender')==self.own_user_id else "incoming"
                c=ev.get('content') or {}
                relates=c.get('m.relates_to') or {}
                if relates.get('rel_type')=='m.replace':
                    # An edit is a new event replacing an older one. Deliver it
                    # under the ORIGINAL event id so the mirror rewrites that
                    # message in place instead of appending "* edited" noise.
                    new_content=c.get('m.new_content') or {}
                    body=new_content.get('body'); original=relates.get('event_id')
                    if not (isinstance(body,str) and body and isinstance(original,str) and original):
                        continue
                    if len(out)>=limit: raise RuntimeError('Matrix batch exceeds limit')
                    out.append(MatrixMessage(room_id,original,str(ev.get('sender') or ''),body,timestamp,direction))
                    continue
                if c.get('msgtype')!='m.text' or not isinstance(c.get('body'),str): continue
                if len(out)>=limit: raise RuntimeError('Matrix batch exceeds limit')
                out.append(MatrixMessage(room_id,str(ev.get('event_id') or ''),str(ev.get('sender') or ''),c['body'],timestamp,direction))
        if duplicate_events:
            logging.getLogger(__name__).warning(
                "Matrix projection skipped reason=duplicate_event_id count=%d", duplicate_events)
        return [m for m in out if m.event_id and m.sender],nxt
