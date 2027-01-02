"""Selected protected Secretary API receipt projection; no queue or provider access."""
import json
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_secretary_call_readback_for,
)


def secretary_readback_facts(request_id, owner, recipient, row, deliveries):
    return {'request_id': request_id, 'owner': owner, 'recipient': recipient,
            'row': None if row is None else {key: row[key] for key in ('event_id','incident_id','payload_json')},
            'deliveries': [{key: value[key] for key in ('id','channel','status','result_json')} for value in deliveries]}


def legacy_secretary_readback(facts):
    request_id, owner, recipient = facts['request_id'], facts['owner'], facts['recipient']
    row, deliveries = facts['row'], facts['deliveries']
    result = {'requestId': request_id, 'callId': None, 'recipientE164': recipient,
              'state': 'NOT_FOUND', 'receipt': None, 'ownerUserId': owner, 'sourceRef': None}
    if row is None:
        return {'ok': True, 'result': result}
    try:
        saved = json.loads(row['payload_json']).get('secretary_call')
    except (ValueError,TypeError,AttributeError):
        saved = None
    if (not isinstance(saved,dict) or saved.get('requestId') != request_id
            or saved.get('ownerUserId') != owner or saved.get('recipientE164') != recipient
            or not isinstance(saved.get('sourceRef'),str)):
        return {'ok':False,'error':'RECORD_BINDING_INVALID'}
    if len(deliveries)>1 or any(delivery['channel']!='phone.call' for delivery in deliveries):
        return {'ok':False,'error':'DELIVERY_BINDING_INVALID'}
    delivery = deliveries[0] if deliveries else None
    states = {'queued':'QUEUED','claimed':'DISPATCHING','sending':'UNKNOWN','uncertain':'UNKNOWN',
              'sent':'INITIATED','failed':'FAILED','cancelled':'CANCELLED','superseded':'CANCELLED'}
    state = states.get(delivery['status'],'UNKNOWN') if delivery else 'SUPPRESSED'
    try:
        provider = json.loads(delivery['result_json'] or '{}') if delivery else {}
    except (ValueError,TypeError):
        provider = {}
    primary, alias = (provider.get('call_id'),provider.get('callId')) if isinstance(provider,dict) else (None,None)
    call_id = None if primary and alias and primary != alias else primary or alias
    call_id = call_id if isinstance(call_id,str) and 0<len(call_id)<=256 else None
    if state=='INITIATED' and call_id is None:
        state='UNKNOWN'
    result.update(callId=call_id,state=state,sourceRef=saved['sourceRef'],receipt={
        'eventId':row['event_id'],'incidentId':row['incident_id'],
        'deliveryId':delivery['id'] if delivery else None,
        'deliveryState':delivery['status'] if delivery else 'suppressed','callId':call_id})
    return {'ok': True,'result': result}


def select_secretary_readback():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return lambda request_id, owner, recipient, row, deliveries: legacy_secretary_readback(
            secretary_readback_facts(request_id,owner,recipient,row,deliveries))
    native = native_voice_secretary_call_readback_for(evaluate)
    if native is None:
        raise CoreBindingError()

    def project(request_id, owner, recipient, row, deliveries):
        facts = secretary_readback_facts(request_id,owner,recipient,row,deliveries)
        response = json.loads(native(json.dumps(facts,ensure_ascii=False,allow_nan=False)))
        if not isinstance(response,dict):
            raise CoreBindingError()
        if response.get('ok') is True:
            result = response.get('result')
            if not isinstance(result,dict) or (result.get('requestId'),result.get('ownerUserId'),result.get('recipientE164')) != (request_id,owner,recipient):
                raise CoreBindingError()
        elif response.get('ok') is not False or response.get('error') not in ('RECORD_BINDING_INVALID','DELIVERY_BINDING_INVALID'):
            raise CoreBindingError()
        return response

    return project
