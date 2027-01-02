"""Account-scoped native scheduling; never fall back to an immediate reply."""
import time

from .connector_contract import ConnectorError
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator


def _native_check(evaluator, payload, allowed):
    outcome = evaluate_result(evaluator, 'scheduling.preflight', payload)
    if type(outcome) is not dict or set(outcome) != {'error'}:
        raise CoreBindingError()
    error = outcome['error']
    if error is not None:
        if type(error) is not str or error not in allowed:
            raise CoreBindingError()
        raise ValueError(error)


def _native_initial(evaluator, op, args):
    confirmed = args.get('confirm') is True
    date_present = 'schedule_date' in args
    delta = None
    # Preserve when the legacy path samples the clock; no time-zone parsing.
    # Reduce arbitrary Python ints to a typed elapsed-seconds wire value:
    # every value outside signed i64 is necessarily outside the valid window.
    if (op == 'scheduled_list' or confirmed) and (date_present or op == 'schedule'):
        when = args.get('schedule_date')
        now = int(time.time())
        if type(when) is int:
            elapsed = when - now
            if -(1 << 63) <= elapsed < (1 << 63):
                delta = elapsed
    _native_check(evaluator, dict(phase='before_lookup', operation=op, confirmed=confirmed,
        date_present=date_present, delta_seconds=delta),
        ('exact_confirmation_required', 'invalid_schedule_date', 'unknown_tool'))


def _native_mutation(evaluator, op, args):
    # Type/truthiness lexemes preserve the Python boundary without serializing
    # message contents, account IDs, versions, or unbounded integer IDs.
    is_integer = type(args.get('message_id')) is int
    _native_check(evaluator, dict(phase='after_account', operation=op,
        message_id_integer=is_integer, version_truthy=op != 'scheduled_list' and is_integer
        and bool(args.get('expected_version')), date_present='schedule_date' in args,
        text_is_string=isinstance(args.get('text'), str)),
        ('scheduled_version_required', 'scheduled_change_required'))


def dispatch(store, service, principal, name, args):
    user = principal.user_id
    op = name.rsplit('.',1)[-1]
    if principal.read_only or not store.send_enabled(user_id=user) or not store.capability_enabled('send',user_id=user):
        raise PermissionError('outbound_delivery_disabled')
    # REMOVE_AFTER 2027-02-21: remove both Python preflight rollback branches
    # after native scheduling parity and read-mode migration.
    evaluator = store_read_evaluator(store)
    when = args.get('schedule_date')
    if evaluator is None:
        if op != 'scheduled_list' and args.get('confirm') is not True:
            raise ValueError('exact_confirmation_required')
        if 'schedule_date' in args or op == 'schedule':
            now = int(time.time())
            if type(when) is not int or not now+60 <= when < now+366*86400:
                raise ValueError('invalid_schedule_date')
    else:
        _native_initial(evaluator, op, args)
    try:
        if op == 'schedule':
            from .mcp_surface import UserIOMcpSurface
            snapshot, problem = UserIOMcpSurface._snapshot(args)
            if not snapshot:
                raise ValueError(problem)
            draft = service.approve(args['draft_id'],user_id=user,expected_snapshot=snapshot,schedule_date=when)
            return dict(ok=True,scheduled=True,sent=False,delivery_status='scheduled',delivery_confirmed=False,
                        schedule_date=when,draft_id=draft.id,receipt=draft.receipt,replay=draft.replayed,
                        message_ids=[int(x) for x in draft.receipt.split(':')[-1].split(',')],retry_allowed=False)
        if op not in ('scheduled_list','scheduled_edit','scheduled_cancel'):
            raise ValueError('unknown_tool')
        conv = store.conversation(args['conversation_id'],user_id=user)
        if not conv:
            raise KeyError('conversation not found')
        if not store.route_allowed(user_id=user,source=conv['source'],route_id=conv['route_id']):
            raise PermissionError('route_disabled')
        ref = conv['account_ref']
        if not any(a['id']==ref and a['enabled'] and 'reply' in a['capabilities'] and 'read' in a['capabilities']
                   for a in store.accounts(user_id=user)) or not store.capability_enabled('read',user_id=user):
            raise PermissionError('account_unavailable')
        if evaluator is None:
            if op != 'scheduled_list' and (type(args.get('message_id')) is not int or not args.get('expected_version')):
                raise ValueError('scheduled_version_required')
            if op == 'scheduled_edit' and 'schedule_date' not in args and not isinstance(args.get('text'),str):
                raise ValueError('scheduled_change_required')
        else:
            _native_mutation(evaluator, op, args)
        target = {**args,'conversation_id':conv['id'],'peer_ref':conv['peer_id']}
        return {'ok':True,**service.connector_registry.execute(user,ref,op,target)}
    except ConnectorError as exc:
        return {'ok':False,'error':str(exc),'retry_allowed':False,'check':'userio.messages.scheduled_list'}
