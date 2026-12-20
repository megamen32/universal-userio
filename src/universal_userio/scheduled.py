"""Account-scoped native scheduling; never fall back to an immediate reply."""
import time

from .connector_contract import ConnectorError


def dispatch(store, service, principal, name, args):
    user = principal.user_id
    op = name.rsplit('.',1)[-1]
    if principal.read_only or not store.send_enabled(user_id=user) or not store.capability_enabled('send',user_id=user):
        raise PermissionError('outbound_delivery_disabled')
    if op != 'scheduled_list' and args.get('confirm') is not True:
        raise ValueError('exact_confirmation_required')
    if 'schedule_date' in args or op == 'schedule':
        when = args.get('schedule_date')
        now = int(time.time())
        if type(when) is not int or not now+60 <= when < now+366*86400:
            raise ValueError('invalid_schedule_date')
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
        if not conv or not store.route_allowed(user_id=user,source=conv['source'],route_id=conv['route_id']):
            raise PermissionError('route_disabled')
        ref = conv['account_ref']
        if not any(a['id']==ref and a['enabled'] and 'reply' in a['capabilities'] and 'read' in a['capabilities']
                   for a in store.accounts(user_id=user)) or not store.capability_enabled('read',user_id=user):
            raise PermissionError('account_unavailable')
        if op != 'scheduled_list' and (type(args.get('message_id')) is not int or not args.get('expected_version')):
            raise ValueError('scheduled_version_required')
        if op == 'scheduled_edit' and 'schedule_date' not in args and not isinstance(args.get('text'),str):
            raise ValueError('scheduled_change_required')
        target = {**args,'conversation_id':conv['id'],'peer_ref':conv['peer_id']}
        return {'ok':True,**service.connector_registry.execute(user,ref,op,target)}
    except ConnectorError as exc:
        return {'ok':False,'error':str(exc),'retry_allowed':False,'check':'userio.messages.scheduled_list'}
