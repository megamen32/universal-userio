"""Low-level Android SMS Gateway client with no UserIO runtime dependencies."""
from __future__ import annotations
import json
import urllib.error
import urllib.request
import urllib.parse
from dataclasses import dataclass
from datetime import datetime
from typing import Any, Mapping
from userio_adapter_sdk import AdapterNotSupported

@dataclass(frozen=True, slots=True)
class SmsInboundMessage:
    message_id: str
    sender: str
    body: str
    received_at: float
    device_id: str = ''
    direction: str = 'incoming'
    provider_read: bool | None = None
    outbox_receipt: str = ''


def sms_address(value: str) -> str:
    """Keep short codes and sender names; normalize Russian phone formatting."""
    value = value.strip()
    digits = ''.join(c for c in value if c.isdigit())
    if len(digits) == 11 and digits[0] in '78' and all(c.isdigit() or c in '+ ()-' for c in value):
        return '+7' + digits[1:]
    return value

_CONFIGURED_INBOUND_PROJECTION = object()


def _native_inbound_rows(messages, evaluator):
    from universal_userio.rust_core_binding import CoreBindingError, evaluate_result

    # Only the four ordinary decoded fields enter the pure local plan.
    # Device filtering and Python's existing ISO/timezone semantics stay below.
    fields = ("id", "from", "body", "receivedAt")
    facts = [{key: item.get(key) if isinstance(item, Mapping)
              and isinstance(item.get(key), str) else None for key in fields}
             for item in messages]
    result = evaluate_result(evaluator, "adapter.sms.decode_inbound", {"messages": facts})
    if type(result) is not dict or set(result) != {"indices"} or type(result["indices"]) is not list:
        raise CoreBindingError()
    last = -1
    for index in result["indices"]:
        if (type(index) is not int or not last < index < len(messages)
                or any(facts[index][key] is None for key in fields)):
            raise CoreBindingError()
        last = index
        yield messages[index]


class AndroidSmsGatewayClient:
    def __init__(self, url: str, token: str, *, runner: Any = urllib.request.urlopen,
                 projection_evaluator=_CONFIGURED_INBOUND_PROJECTION, original_status_reader=None, native_sender=None,
                 run_native_read=None) -> None:
        self._url, self._token, self._runner = url.rstrip('/'), token, runner
        self._projection_evaluator = projection_evaluator
        self._configured_inbound_transport = runner is urllib.request.urlopen
        self._original_status_reader = original_status_reader
        self._native_sender = native_sender
        self._run_native_read = run_native_read or (lambda read: read())
    def inbound(self, *, device_id: str = '') -> list[SmsInboundMessage]:
        from universal_userio.rust_core_binding import (
            configured_read_evaluator, native_sms_inbound_reader_for,
        )
        if self._projection_evaluator is _CONFIGURED_INBOUND_PROJECTION:
            self._projection_evaluator = configured_read_evaluator()
        # Explicit injected HTTP runners retain their contract; only the
        # already configured production gateway uses this native effect.
        reader = (native_sms_inbound_reader_for(self._projection_evaluator)
                  if self._configured_inbound_transport else None)
        if reader is not None:
            try:
                messages = self._run_native_read(lambda: reader(self._url, self._token, device_id))
            except Exception:
                raise RuntimeError('native SMS inbound unavailable') from None
        else:
            # REMOVE_AFTER 2027-03-31: explicit Python transport rollback.
            result=self._request('GET','/v1/inbound'+('?device_id='+urllib.parse.quote(device_id,safe='') if device_id else '')); messages=result.get('messages')
        if not isinstance(messages,list): raise RuntimeError('Android SMS Gateway returned invalid inbound messages')
        if reader is None and self._projection_evaluator is not None:
            rows = _native_inbound_rows(messages, self._projection_evaluator)
        else:
            # Retain exact shape and scope checks at the host import boundary.
            # REMOVE_AFTER 2027-03-31: Python rollback for inbound row selection.
            rows = (item for item in messages if isinstance(item, Mapping)
                    and all(isinstance(item.get(k), str) and item[k].strip()
                            for k in ('id', 'from', 'body', 'receivedAt')))
        out=[]
        for item in rows:
            mid,sender,body,received=item.get('id'),item.get('from'),item.get('body'),item.get('receivedAt')
            try: ts=datetime.fromisoformat(received.replace('Z','+00:00')).timestamp()
            except ValueError: continue
            row_device=str(item.get('device_id') or '')
            if device_id and row_device != device_id: continue
            out.append(SmsInboundMessage(mid,sender,body,ts,row_device))
        return out
    def history(self, *, after_id: int = 0, snapshot_id: int = 0, limit: int = 100,
                pending_ids: list[int] | None = None) -> dict[str, Any]:
        pending_ids = pending_ids or []
        if len(pending_ids)>100 or any(type(i) is not int or i<=0 for i in pending_ids):
            raise ValueError('Invalid pending native SMS IDs')
        from universal_userio.rust_core_binding import (
            configured_read_evaluator, native_sms_history_reader_for,
        )
        reader = None
        if self._configured_inbound_transport:
            if self._projection_evaluator is _CONFIGURED_INBOUND_PROJECTION:
                self._projection_evaluator = configured_read_evaluator()
            reader = native_sms_history_reader_for(self._projection_evaluator)
        if reader is not None:
            if (type(after_id) is not int or after_id < 0 or type(snapshot_id) is not int
                    or snapshot_id < 0 or (snapshot_id and snapshot_id < after_id)
                    or type(limit) is not int or limit != 100):
                raise ValueError('Invalid native SMS history position')
            try:
                result=self._run_native_read(lambda: reader(self._url,self._token,after_id,snapshot_id,pending_ids))
            except Exception:
                raise RuntimeError('native SMS history unavailable') from None
            if (not isinstance(result,dict) or not isinstance(result.get('messages'),list)
                    or len(result['messages']) > 200
                    or type(result.get('next_after_id')) is not int or result['next_after_id'] < after_id
                    or type(result.get('snapshot_id')) is not int or result['snapshot_id'] < 0
                    or type(result.get('has_more')) is not bool
                    or (result['has_more'] and result['snapshot_id'] < result['next_after_id'])):
                raise RuntimeError('Invalid native SMS history response')
        else:
            # REMOVE_AFTER 2027-03-31: explicit Python runtime rollback.
            params={'after_id':after_id,'snapshot_id':snapshot_id,'limit':limit}
            if pending_ids:
                params['pending_ids']=','.join(map(str,pending_ids))
            query=urllib.parse.urlencode(params)
            result=self._request('GET','/v1/history?'+query,timeout=65)
        pending=result.get('pending_ids',[])
        if not isinstance(pending,list) or len(pending)>100 or any(type(i) is not int or i<=0 for i in pending):
            raise RuntimeError('Invalid pending native SMS response')
        result['pending_ids']=pending
        messages=[]
        for item in result.get('messages',[]):
            if item.get('direction') not in ('incoming','outgoing'):
                continue  # Failed/outbox drafts are not delivered conversations.
            mid=str(item.get('id') or '')
            address=sms_address(str(item.get('contact_number') or ''))
            body=item.get('body')
            if not mid.startswith('sms-native:') or not address or not isinstance(body,str):
                raise RuntimeError('Invalid native SMS history identity')
            received=datetime.fromisoformat(str(item['receivedAt']).replace('Z','+00:00')).timestamp()
            messages.append(SmsInboundMessage(mid,address,body,received,direction=item['direction'],provider_read=item.get('provider_read'),outbox_receipt=str(item.get('receipt_id') or '')))
        result['messages']=messages
        return result
    def send(self, *, to: str, body: str, device_id: str = '', idempotency_key: str = '') -> str:
        if self._native_sender is not None:
            if not all(isinstance(v,str) for v in (to,body,device_id,idempotency_key)) or not to or not idempotency_key:
                raise RuntimeError('Exact original SMS send scope required')
            try:
                result=self._native_sender(self._url,self._token,to,body,idempotency_key,device_id)
            except Exception:
                raise RuntimeError('native SMS send outcome unknown') from None
            if (type(result) is not dict or set(result)!={'id','status','idempotency_key','device_id'}
                    or result['idempotency_key']!=idempotency_key or result['device_id']!=device_id):
                raise RuntimeError('native SMS send receipt invalid')
        else:
            # REMOVE_AFTER 2027-03-31: explicit Python runtime rollback.
            payload={'to':to,'body':body}
            if device_id: payload['device_id']=device_id
            result=self._request('POST','/v1/messages',payload,idempotency_key=idempotency_key)
        receipt=result.get('id')
        if not isinstance(receipt,str) or not receipt: raise RuntimeError('Android SMS Gateway returned no accepted-message receipt')
        if result.get('status') not in {'accepted_by_android','queued_for_device'}: raise RuntimeError('Android SMS Gateway did not accept the message')
        return receipt
    def original_send_status(self, *, to: str, body: str,
                             idempotency_key: str,
                             device_id: str = '') -> dict[str, Any] | None:
        """Read the original provider task via exact key + payload hashes only.

        The gateway checks its durable queue. No send, enqueue, or retry
        occurs here. Missing/unknown/cancelled states are not negative proof.
        """
        import hashlib
        if (not all(isinstance(v, str) for v in (to, body, idempotency_key, device_id))
                or not to or not body.strip() or not idempotency_key):
            raise ValueError('Exact original SMS attempt required')
        recipient_hash = hashlib.sha256(to.encode()).hexdigest()
        body_hash = hashlib.sha256(body.strip().encode()).hexdigest()
        if self._original_status_reader is not None:
            try:
                row = self._original_status_reader(self._url, self._token, recipient_hash,
                    body_hash, idempotency_key, device_id)
            except Exception:
                raise RuntimeError('native SMS original journal unavailable') from None
            if row is None:
                return None
        else:
            # REMOVE_AFTER 2027-03-31: explicit Python runtime rollback.
            query = urllib.parse.urlencode({
                'recipient_sha256': recipient_hash,
                'body_sha256': body_hash,
                **({'device_id': device_id} if device_id else {}),
            })
            try:
                row = self._request('GET', '/v1/original-send?' + query,
                                    idempotency_key=idempotency_key)
            except RuntimeError as error:
                if str(error) == 'Android SMS Gateway returned HTTP 404':
                    return None
                raise
        if not isinstance(row, dict) or row.get('id') is None:
            raise RuntimeError('SMS original status response is invalid')
        if device_id and row.get('device_id') != device_id:
            raise RuntimeError('SMS original status returned a foreign device')
        if row.get('status') not in {
                'sent', 'ok', 'queued_for_device', 'sending',
                'unknown', 'expired', 'failed'}:
            raise RuntimeError('SMS original status is unrecognized')
        return row

    def enroll(self, *, user_id: str, device_id: str, account_id: str) -> dict[str, Any]:
        return self._request('POST','/v1/agent/enroll',{'user_id':user_id,'device_id':device_id,'account_id':account_id},success_statuses=(200,201,202))
    def _request(self, method: str, path: str, payload: Mapping[str,str] | None=None, *, idempotency_key: str = '', timeout: float = 8, success_statuses: tuple[int,...] = (200,202)) -> dict[str,Any]:
        headers={'Authorization':f'Bearer {self._token}','Content-Type':'application/json'}
        if idempotency_key: headers['Idempotency-Key']=idempotency_key
        req=urllib.request.Request(self._url+path,data=None if payload is None else json.dumps(payload,ensure_ascii=False).encode(),headers=headers,method=method)
        try:
            with self._runner(req,timeout=timeout) as response: status,raw=int(response.status),response.read()
        except urllib.error.HTTPError as error: raise RuntimeError(f'Android SMS Gateway returned HTTP {error.code}') from error
        except urllib.error.URLError as error: raise AdapterNotSupported(f'Android SMS Gateway is unavailable: {error.reason}') from error
        if status not in success_statuses: raise RuntimeError(f'Android SMS Gateway returned HTTP {status}')
        result=json.loads(raw)
        if not isinstance(result,dict): raise RuntimeError('Android SMS Gateway returned invalid JSON')
        return result
