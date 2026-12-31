"""Durable UserIO Telegram calls through the existing Secretary relay client."""
from __future__ import annotations

import asyncio
import json
import os
from pathlib import Path
import re
import threading
import time
from urllib.parse import quote
import uuid

from .contracts import InboxMessage
from .rust_core_binding import CoreBindingError, configured_read_evaluator, evaluate_result
from .matrix_calls import _close_claim, _generation_proof, _read_claim, _sync_claim
from .telegram_terminal_receipt import (DISCARD_RECEIPT, relay_call_peer,
                                        validated_discard, terminal_missed_proof)

ROOT = Path('/var/lib/universal-userio/telegram-calls')
PREFIX = '/userio/telegram/calls/'
_NOTICEPLACE_SCOPE_AUTHORITY = object()
FENCE_MARKER = '.noticeplace-telegram-generation'
FENCE_CLOSE_TYPE = 'noticeplace-telegram-close-fenced-v1'
FENCE_ADMISSION_TYPE = 'noticeplace-telegram-admission-fenced-v1'


def _call_id(user_id, request_id):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, 'userio:telegram:'+user_id+':'+request_id))


def _call_binding(user_id, account_ref, target, request_id):
    return dict(user_id=user_id, account_ref=account_ref, target=target, request_id=request_id)


def _record_binding(record):
    return _call_binding(record['owner_user_id'], record['account_ref'], record['target'],
                         record['request_id'])


def _valid_destination(account_ref, target):
    return (isinstance(account_ref, str) and isinstance(target, str)
            and re.fullmatch(r'[1-9][0-9]{0,18}', target) is not None
            and re.fullmatch(r'telegram:[1-9][0-9]{0,18}', account_ref) is not None
            and account_ref.split(':', 1)[1] != target)


def record_call_error(record, event):
    if event.get('recoverable') is True:
        record['warning'] = str(event.get('reason') or 'voice_recognition_incomplete')[:80]
    else:
        record['error'] = str(event.get('reason') or 'voice_transport_error')[:80]
        if record['status'] not in {'unknown','completed','unanswered'}:
            record['status'] = 'failed'


def relay_request_id(worker_id):
    # Existing relay ledger requires8..128 safe characters; preserve the local
    # short counter separately for the worker's pending Future.
    if not isinstance(worker_id,str) or not re.fullmatch(r'[1-9][0-9]{0,18}',worker_id):
        raise ValueError('invalid worker request counter')
    return 'rpc-'+worker_id.zfill(8)


def _worker_dial_action(evaluate, attempted, stopping, terminal):
    if evaluate is None:  # explicit Python rollback, REMOVE_AFTER 2027-03-07
        return 'duplicate' if attempted else 'refuse' if stopping or terminal else 'allow'
    result = evaluate_result(evaluate, 'telegram.plan_worker_dial', {'attempted':attempted,'stopping':stopping,'terminal':terminal})
    if (type(result) is not dict or set(result) != {'action'}
            or result['action'] not in {'allow','duplicate','refuse'}
            or result['action'] == 'allow' and (attempted or stopping or terminal)
            or result['action'] == 'duplicate' and not attempted):
        raise CoreBindingError()
    return result['action']


def _legacy_worker_lifecycle(status, answered, kind, rpc_attempted):
    if kind == 'disconnect':
        return dict(status=('unknown' if rpc_attempted else 'failed') if status in {'accepted','ringing','active'} else status, answered=answered)
    if kind == 'ended':
        if status in {'completed','unanswered','unknown'}:
            return None
        return dict(status='completed' if answered else 'unanswered', answered=answered)
    if status not in {'accepted','ringing','active'} or status == 'active' and kind == 'prepared':
        return None
    return dict(status='ringing' if kind == 'prepared' else 'active', answered=answered or kind != 'prepared')


def _worker_lifecycle(evaluate, record, kind, rpc_attempted):
    status, answered = record['status'], record['answered']
    if evaluate is None:  # explicit Python rollback, REMOVE_AFTER 2027-03-07
        return _legacy_worker_lifecycle(status, answered, kind, rpc_attempted)
    result = evaluate_result(evaluate, 'telegram.worker_lifecycle', {'status':status,'answered':answered,'kind':kind,'rpc_attempted':rpc_attempted})
    if (type(result) is not dict or set(result) != {'action','status','answered'}
            or result['action'] not in {'apply','ignore'} or type(result['answered']) is not bool):
        raise CoreBindingError()
    state, new_answer = result['status'],result['answered']
    if result['action'] == 'ignore':
        if kind == 'disconnect' or state != status or new_answer is not answered:
            raise CoreBindingError()
        return None
    if kind == 'disconnect':
        expected = ('unknown' if rpc_attempted else 'failed') if status in {'accepted','ringing','active'} else status
        if state != expected or new_answer is not answered:
            raise CoreBindingError()
    elif kind == 'ended':
        if (status in {'completed','unanswered','unknown'} or state != ('completed' if answered else 'unanswered') or new_answer is not answered):
            raise CoreBindingError()
    elif (status not in {'accepted','ringing','active'} or status == 'active' and kind == 'prepared'
            or state != ('ringing' if kind == 'prepared' else 'active') or new_answer is not (answered or kind != 'prepared')):
        raise CoreBindingError()
    return dict(status=state, answered=new_answer)


class TelegramCalls:
    def __init__(self, service, root=None):
        self.service, self.root = service, Path(root or ROOT)
        self.lock = threading.RLock(); self.active = {}

    def _save(self, record):
        with self.lock:
            folder = self.root/record['call_id']
            previous = folder / "call.json"
            if previous.exists() and json.loads(previous.read_text()).get("stop_requested") is True:
                record["stop_requested"] = True
            if 'store_generation' not in record:
                folder.mkdir(parents=True, exist_ok=True, mode=0o700)
            temporary = folder/('.call-'+uuid.uuid4().hex)
            with temporary.open('x') as output:
                os.chmod(temporary,0o600); json.dump(record,output,ensure_ascii=False)
                output.flush(); os.fsync(output.fileno())
            os.replace(temporary,folder/'call.json')

    def get(self, call_id, user_id):
        call_id=str(uuid.UUID(call_id))
        try: record=json.loads((self.root/call_id/'call.json').read_text())
        except FileNotFoundError: raise KeyError('call not found') from None
        if record['owner_user_id'] != user_id: raise KeyError('call not found')
        if record['status'] in {'accepted','ringing','active'} and call_id not in self.active:
            record['status']='unknown'
        return record

    def stop(self, call_id, user_id):
        with self.lock:
            record=self.get(call_id,user_id)
            stop=self.active.get(record['call_id'])
            if stop is not None:
                record['stop_requested']=True
                self._save(record)
                stop.set()
            return self.get(call_id,user_id)

    def validate_generation(self, generation, previous=None):
        proof = _generation_proof(self.root, generation, FENCE_MARKER, 'Telegram')
        if previous is not None and proof != previous:
            raise PermissionError('Telegram fenced store generation changed')
        return proof

    def get_fenced(self, call_id, user_id, generation, proof):
        self._require_owner(user_id)
        self.validate_generation(generation, proof)
        call_id = str(uuid.UUID(call_id))
        folder = self.root/call_id
        path = folder/'call.json'
        if not path.exists():
            raise KeyError('call not found')
        record = _read_claim(path)
        if ((folder/'closed.json').exists() or record is None or record.get('call_id') != call_id
                or record.get('owner_user_id') != user_id
                or record.get('status') not in ('accepted','ringing','active','failed','unknown','completed','unanswered')
                or type(record.get('answered')) is not bool):
            raise ValueError('call request conflict')
        if record.get('store_generation') != generation:
            raise ValueError('call request generation conflict')
        self.validate_generation(generation, proof)
        if terminal_missed_proof(record):
            try:
                _sync_claim(folder)
                self.validate_generation(generation, proof)
            except OSError:
                record.pop('relay_terminal_missed',None)
        else:
            # Never pass an unverified receipt to a later policy read. It
            # did not cross this generation-bound durability check.
            record.pop('relay_terminal_missed',None)
        if record['status'] in ('accepted','ringing','active') and call_id not in self.active:
            record['status'] = 'unknown'
        return record

    def _require_owner(self, user_id):
        if user_id != self.service._store.default_user_id:
            raise PermissionError('voice gateway is bound to its owner')
        if not self.service._store.capability_enabled('send', user_id=user_id):
            raise PermissionError('send capability disabled')

    def _account(self, user_id, account_ref):
        return next((a for a in self.service._store.accounts(user_id=user_id)
                     if a['id']==account_ref and a['provider']=='telegram' and a['enabled']), None)

    def close_noticeplace(self, *, user_id, account_ref, target, request_id,
                          store_generation=None, _scope_authority=None):
        """Close only a never-admitted request, not an existing relay call."""
        if _scope_authority is not _NOTICEPLACE_SCOPE_AUTHORITY:
            raise PermissionError('call closure scope is server-controlled')
        self._require_owner(user_id)
        if not (_valid_destination(account_ref, target) and isinstance(request_id, str)
                and 16 <= len(request_id) <= 128):
            raise ValueError('invalid Notice Place call identity')
        if not self._account(user_id, account_ref):
            raise KeyError('Telegram account not found')
        call_id = _call_id(user_id, request_id)
        binding = _call_binding(user_id, account_ref, target, request_id)
        expected = dict(schema=FENCE_CLOSE_TYPE, call_id=call_id, request_id=request_id,
                        binding=binding, store_generation=store_generation)
        result = dict(call_id=call_id, request_id=request_id, channel='telegram',
                      account_ref=account_ref, target=target, receipt_type=FENCE_CLOSE_TYPE,
                      store_generation=store_generation, outcome='unknown', safe_to_fallback=False)
        with self.lock:
            return _close_claim(self.root, self.active, self.validate_generation,
                                expected, result, _record_binding)

    def start(self, *, user_id, account_ref, target, purpose, request_id,
              greeting='', max_seconds=120, confirm=False, agent_context=None,
              _fence_generation=None, _fence_proof=None, _scope_authority=None):
        if ((_fence_generation is not None or _fence_proof is not None)
                and _scope_authority is not _NOTICEPLACE_SCOPE_AUTHORITY):
            raise PermissionError('call request scope is server-controlled')
        if _fence_proof is not None and _fence_generation is None:
            raise PermissionError('Telegram fenced store generation is not authorized')
        proof = (self.validate_generation(_fence_generation, _fence_proof)
                 if _fence_generation is not None else None)
        agent_context = dict(agent_context or {})
        if confirm is not True: raise ValueError('explicit call confirmation required')
        self._require_owner(user_id)
        target=str(target)
        if (not _valid_destination(account_ref, target) or not purpose.strip()
            or not 16<=len(request_id)<=128 or len(purpose)>500 or len(greeting)>1000
            or type(max_seconds) is not int or not 30<=max_seconds<=600):
            raise ValueError('invalid Telegram call bounds')
        call_id = _call_id(user_id, request_id)
        with self.lock:
            if _fence_generation is not None:
                self.validate_generation(_fence_generation, proof)
            folder = self.root/call_id
            if (folder/'call.json').exists():
                previous = (self.get_fenced(call_id, user_id, _fence_generation, proof)
                            if _fence_generation is not None else self.get(call_id,user_id))
                if (previous['account_ref'],previous['target'],previous['purpose'],previous['greeting'],previous['max_seconds']) != (account_ref,target,purpose,greeting,max_seconds):
                    raise ValueError('request ID already belongs to another call')
                if previous.get('agent_context', {}) != agent_context:
                    raise ValueError('request ID already belongs to another context')
                if _fence_generation is not None and _record_binding(previous) != _call_binding(
                        user_id, account_ref, target, request_id):
                    raise ValueError('call request conflict')
                return previous
            if (folder/'closed.json').exists():
                expected = dict(schema=FENCE_CLOSE_TYPE, call_id=call_id, request_id=request_id,
                                binding=_call_binding(user_id, account_ref, target, request_id),
                                store_generation=_fence_generation)
                if _read_claim(folder/'closed.json') != expected:
                    raise ValueError('call request conflict')
                raise ValueError('call request closed')
            if folder.exists():
                raise ValueError('call request conflict')
            account = self._account(user_id, account_ref)
            provider = self.service.messenger_providers.get(account_ref)
            if not account or not provider or provider.authorized_user!=user_id:
                raise PermissionError('existing account-bound Telegram relay required')
            if self.active: raise RuntimeError('a Telegram call is already active')
            # A fresh read verifies the existing sender; it never creates a client.
            provider._capabilities()
            if provider.account_ref!=account_ref or provider.sender_id!=account_ref.split(':',1)[1]:
                raise ValueError('relay caller identity changed')
            if _fence_generation is not None:
                self.validate_generation(_fence_generation, proof)
            else:
                self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
            try:
                folder.mkdir(mode=0o700)
            except FileExistsError:
                raise ValueError('call request conflict') from None
            record={'call_id':call_id,'admission_id':call_id,'owner_user_id':user_id,
                    'agent_context':agent_context,
                    'account_ref':account_ref,'target':target,'purpose':purpose,'greeting':greeting,
                    'max_seconds':max_seconds,'status':'accepted','answered':False,'started_at':time.time()}
            if _fence_generation is not None:
                record.update(store_generation=_fence_generation, request_id=request_id)
            self._save(record)
            # Ordinary and fenced admissions share the no-redial contract:
            # the directory entry must survive a crash before dispatch.
            _sync_claim(folder)
            if _fence_generation is not None:
                self.validate_generation(_fence_generation, proof)
            stop=threading.Event(); self.active[call_id]=stop
            try:
                threading.Thread(target=self._run,args=(record,provider,stop),daemon=True,
                                 name='userio-telegram-call').start()
            except Exception:
                # The durable claim stays in place. A replay sees unknown,
                # not an active ghost or a fresh request to call again.
                self.active.pop(call_id,None)
                raise
            return record.copy()

    def _emit(self, record, body, direction='system', suffix='status'):
        return self.service.receive(InboxMessage(source='telegram',
            message_id='telegramcall-'+record['call_id']+'-'+suffix,
            sender=record.get('voice_call_id',record['call_id']),body=body,received_at=time.time(),
            peer_id=record['target'],sender_name='ИИ-секретарь',conversation_kind='direct',
            direction=direction,reconciliation=True),route_id='telegram',
            user_id=record['owner_user_id'],account_ref=record['account_ref'])

    def _run(self, record, provider, stop):
        try: asyncio.run(self._call(record,provider,stop))
        except Exception as error:
            if record['status'] not in {'completed','unanswered','unknown'}:
                record['status']='unknown' if isinstance(error, CoreBindingError) else 'failed'
            record['error']=type(error).__name__
            self._emit(record,'Не удалось завершить Telegram-звонок. Повторный звонок автоматически не выполняется.',suffix='error')
        finally:
            # A failed terminal save retains the last durable receipt but
            # cannot leave the finished worker registered as active.
            try:
                self._save(record)
            finally:
                with self.lock: self.active.pop(record['call_id'],None)

    # REMOVE_AFTER 2027-02-28: retire direct Python Telegram relay-call orchestration behind a registered call adapter;
    # preserve one account/session owner, stable admission and no redial after unknown.
    async def _call(self, record, provider, stop):
        evaluate = configured_read_evaluator()
        path=PREFIX+quote(record['admission_id'],safe='')
        async def relay(method,suffix,payload=None):
            return await asyncio.to_thread(provider._request,method,path+suffix,payload)
        reader=writer=None; consumer=updates=None; rpc_tasks=set(); transcripts={'caller':[],'assistant':[]}
        rpc_attempted=rpc_uncertain=teardown_confirmed=hangup_sent=False; turns=0
        update_ack=None; update_id=0
        generation=record.get('store_generation')
        generation_proof=self.validate_generation(generation) if generation is not None else None
        original_peer=discard_proof=None
        answer_observed=worker_error=flow_complete=poll_failed=False
        normal_unanswered=ended_events=0
        discard_attempted=False
        try:
            # Claim the existing client's durable admission before any worker RPC.
            await asyncio.to_thread(provider._request,'POST',PREFIX+'start',{
                'admission_id':record['admission_id'],'account_id':record['account_ref'],
                'recipient_id':record['target'],'purpose':record['purpose']})
            reader,writer=await asyncio.open_unix_connection('/run/agentcall/control.sock',limit=65536)
            call={'admission_id':record['admission_id'],'user_id':record['target'],
                  'agent_context':record.get('agent_context', {}),
                  'history_account_ref':record['account_ref'],'peer_label':'Собеседник',
                  'purpose':record['purpose'],'greeting':record['greeting'],'max_seconds':record['max_seconds']}
            async def send(frame):
                writer.write(json.dumps(frame,ensure_ascii=False).encode()+b'\n'); await writer.drain()
            await send({'action':'telegram_transport','call':call})
            async def handle_rpc(event):
                nonlocal rpc_attempted,rpc_uncertain,original_peer,discard_proof,answer_observed,discard_attempted,worker_error
                method=event['method']
                if method=='phone.requestCall':
                    try:
                        action = _worker_dial_action(evaluate, rpc_attempted, hangup_sent or stop.is_set(), record['status'] in {'completed','unanswered','unknown','failed'})
                    except (ValueError,TypeError):
                        worker_error=True
                        action='refuse'
                    if action!='allow' or hangup_sent or stop.is_set():
                        if rpc_attempted:
                            rpc_uncertain=True
                        await send({'type':'rpc_result','request_id':event['request_id'],'error':True})
                        return
                    rpc_attempted=True
                try:
                    rpc_id=relay_request_id(event['request_id'])
                    params=event['params']
                    fenced_missed=False
                    if generation is not None:
                        if method=='phone.confirmCall':
                            answer_observed=True
                        if method=='phone.discardCall':
                            if discard_attempted:
                                discard_proof=None
                                raise ValueError('repeated Telegram discard RPC')
                            discard_attempted=True
                            if params.get('reason')=='missed':
                                if original_peer is None or params.get('peer')!=original_peer:
                                    raise ValueError('Telegram discard peer conflict')
                                fenced_missed=True
                                record['relay_discard_request_id']=rpc_id
                                params=dict(params,receipt_version=DISCARD_RECEIPT,receipt_request_id=rpc_id)
                    result=await relay('POST','/rpc',{'request_id':rpc_id,'method':method,'params':params})
                    value=result['result']
                    if generation is not None and method=='phone.requestCall':
                        if original_peer is not None:
                            raise ValueError('repeated Telegram request receipt')
                        original_peer=relay_call_peer(record,value)
                        record['provider_call_id']=original_peer['id']
                        if value['type']!='phoneCallWaiting':
                            answer_observed=True
                    if fenced_missed:
                        discard_proof=validated_discard(record,original_peer['id'],rpc_id,value)
                    await send({'type':'rpc_result','request_id':event['request_id'],'result':value})
                except Exception:
                    if rpc_attempted:
                        rpc_uncertain=True
                        record['status']='unknown'
                    await send({'type':'rpc_result','request_id':event['request_id'],'error':True})
            async def consume():
                nonlocal rpc_attempted,rpc_uncertain,teardown_confirmed,turns,answer_observed,worker_error,normal_unanswered,ended_events
                while True:
                    line=await reader.readline()
                    if not line:
                        if rpc_tasks: await asyncio.shield(asyncio.gather(*rpc_tasks))
                        teardown_confirmed=True
                        break
                    if len(line)>65536: raise ValueError('voice event exceeds limit')
                    event=json.loads(line); kind=event.get('event')
                    if event.get('ok') is False: raise RuntimeError('voice gateway refused Telegram transport')
                    if kind=='telegram_update_admitted':
                        if update_ack and str(event.get('update_id'))==str(update_id) and not update_ack.done():
                            update_ack.set_result(True)
                        continue
                    if kind=='telegram_rpc':
                        # Handshake packets need concurrent MTProto receipts;
                        # one slow request must not block all control events.
                        if len(rpc_tasks)>=8:
                            done,_=await asyncio.wait(rpc_tasks,return_when=asyncio.FIRST_COMPLETED)
                            for task in done:
                                rpc_tasks.remove(task); task.result()
                        for task in list(rpc_tasks):
                            if task.done(): rpc_tasks.remove(task); task.result()
                        rpc_tasks.add(asyncio.create_task(handle_rpc(event)))
                        continue
                    if event.get('callId'):
                        voice_id=str(uuid.UUID(event['callId']))
                        if record.get('voice_call_id') not in (None,voice_id):
                            worker_error=True
                            continue
                        record['voice_call_id']=voice_id
                    # Explicit IDs stay bound; legacy unanswered may omit ID on this admitted stream.
                    if kind in {'prepared','connected','active','ended'}:
                        if kind in {'connected','active'}:
                            answer_observed=True
                        if kind=='ended':
                            ended_events+=1
                            if event.get('reason')=='unanswered' and record['answered'] is False:
                                normal_unanswered+=1
                        elif record['status'] in {'completed','unanswered'}:
                            worker_error=True
                        update=_worker_lifecycle(evaluate,record,kind,rpc_attempted)
                        if update is None:
                            continue
                        record.update(update)
                        if kind=='prepared':
                            self._emit(record,'ИИ-секретарь звонит через Telegram',suffix='ringing')
                    elif kind=='transcript_final':
                        text=str(event.get('text') or '').strip(); remote=event.get('speaker')=='remote'
                        if text:
                            transcripts['caller' if remote else 'assistant'].append(text); turns+=1
                            self._emit(record,('Собеседник: ' if remote else 'ИИ: ')+text,
                                       'incoming' if remote else 'outgoing',suffix='turn-'+str(turns))
                    elif kind=='error':
                        worker_error=True
                        record_call_error(record, event)
                    self._save(record)
            async def poll():
                nonlocal update_ack,update_id,answer_observed,poll_failed
                try:
                    cursor=0
                    while True:
                        result=await relay('GET','/updates?after='+str(cursor))
                        events=result.get('events',[]); next_cursor=result.get('next_cursor',cursor)
                        if not isinstance(events,list) or len(events)>64 or type(next_cursor) is not int or next_cursor<cursor:
                            raise ValueError('invalid relay update page')
                        for item in events:
                            update=item.get('update',item)
                            if (generation is not None and update.get('type') in
                                    {'phoneCallAccepted','phoneCall'}):
                                # Any accepted frame on this account-bound stream
                                # makes a missed-call conclusion unsafe.
                                answer_observed=True
                            update_id+=1
                            update_ack=asyncio.get_running_loop().create_future()
                            await send({'type':'telegram_update','update':update,'update_id':str(update_id)})
                            await asyncio.wait_for(update_ack,75)
                        cursor=next_cursor
                        await asyncio.sleep(.25)
                except asyncio.CancelledError:
                    raise
                except Exception:
                    poll_failed=True
                    raise
            consumer,updates=asyncio.create_task(consume()),asyncio.create_task(poll())
            # Preparation/ringing/connection are separate from the talk budget.
            # Allow the extra100s granted by the120s answer +60s media windows.
            deadline=time.monotonic()+record['max_seconds']+340
            while not consumer.done() and not updates.done() and not stop.is_set() and time.monotonic()<deadline:
                await asyncio.sleep(.1)
            poll_error=None
            if updates.done():
                try: await updates
                except Exception as error: poll_error=error
            if not consumer.done():
                # Keep RPC replies flowing until the worker has discarded/stopped.
                # A lost update page must not tear down its final RPC channel.
                hangup_sent=True
                await send({'type':'hangup'})
                await asyncio.wait_for(consumer,timeout=70)
            else: await consumer
            record.update(_worker_lifecycle(evaluate,record,'disconnect',rpc_attempted))
            if record.get('voice_call_id'):
                from .call_audio import ARCHIVE
                folder=ARCHIVE/record['voice_call_id']
                if folder.is_dir():
                    transcript=folder/'live-transcript.json'
                    transcript.write_text(json.dumps({k:'\n'.join(v) for k,v in transcripts.items()},ensure_ascii=False))
                    os.chmod(transcript,0o600)
                    self._emit(record,'Звонок завершён через Telegram',suffix='ended')
            if record['status']=='unanswered':
                self._emit(record,'Звонок через Telegram завершён без ответа.',suffix='ended')
            if poll_error: raise poll_error
            flow_complete=True
        finally:
            for task in (consumer,updates):
                if task and not task.done(): task.cancel()
            await asyncio.gather(*(t for t in (consumer,updates) if t),return_exceptions=True)
            if rpc_tasks:
                await asyncio.gather(*rpc_tasks,return_exceptions=True)
            if writer:
                writer.close()
                try: await writer.wait_closed()
                except OSError: pass
            # Local status reconciliation only. Never retry a provider RPC or dial.
            try:
                status=await relay('GET','/status')
                record['relay_status']=str(status.get('state') or '')[:80]
                uncertain=(status.get('state') in {'CLAIMED','UNKNOWN'} and status.get('provider_attempted') is True)
                if rpc_uncertain or uncertain or rpc_attempted and not teardown_confirmed:
                    record['status']='unknown'
                    record['relay_reconciliation']='pending'
                else:
                    await relay('POST','/close',{})
                    if (generation is not None and flow_complete and normal_unanswered==ended_events==1
                            and teardown_confirmed and not answer_observed and not worker_error
                            and not rpc_uncertain and not poll_failed and not hangup_sent and not stop.is_set()
                            and discard_proof is not None
                            and record['status']=='unanswered' and record['answered'] is False
                            and status.get('state') in {'ACCEPTED','CLOSED'}
                            and status.get('provider_attempted') is True):
                        self.validate_generation(generation,generation_proof)
                        record['relay_terminal_missed']=discard_proof
                        self._save(record)
                        _sync_claim(self.root/record['call_id'])
                        self.validate_generation(generation,generation_proof)
            except Exception:
                record.pop('relay_terminal_missed',None)
                record['relay_reconciliation']='unavailable'
                if rpc_attempted and (rpc_uncertain or not teardown_confirmed): record['status']='unknown'


def calls_for(service):
    with service._manual_send_lock:
        manager=getattr(service,'_telegram_calls',None)
        if manager is None: manager=service._telegram_calls=TelegramCalls(service)
    return manager
