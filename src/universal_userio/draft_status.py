"""Exact local counter-read for durable draft mutations (no provider calls)."""
from __future__ import annotations

import hashlib
import re


def manual_draft_id(user, request_id):
    if not isinstance(request_id,str) or not re.fullmatch(r"[a-zA-Z0-9_-]{16,80}",request_id):
        raise ValueError('request_id_required')
    return 'draft_web_' + hashlib.sha256(f"{user}:{request_id}".encode()).hexdigest()


# REMOVE_AFTER 2027-02-28: replace Python counter-read with the Rust draft query boundary once the same journal and scope gates are authoritative.
def read_draft_status(store, principal, arguments):
    # Drafts can contain unsent content. Use the same write-authority scope
    # as prepare/update/delete, even though this operation is read-only.
    try:
        if principal.read_only:
            raise PermissionError('read_only_token')
        if principal.meeting_recorder:
            raise PermissionError('draft_scope_denied')
        user=principal.user_id
        if not store.capability_enabled('send',user_id=user):
            raise PermissionError('send_capability_disabled')
        if set(arguments)-{'conversation_id','draft_id','request_id'}:
            raise ValueError('invalid_draft_status_arguments')
        cid=arguments.get('conversation_id')
        draft_id,request=arguments.get('draft_id'),arguments.get('request_id')
        if not isinstance(cid,str) or not cid or bool(draft_id)==bool(request):
            raise ValueError('exact_chat_and_draft_or_request_required')
        if request:
            draft_id=manual_draft_id(user,request)
        if not isinstance(draft_id,str) or len(draft_id)>256:
            raise ValueError('invalid_draft_id')
        with store._lock:
            conv=store.conversation(cid,user_id=user)
            if not conv:
                raise KeyError('conversation_not_found')
            if principal.messenger_grants is not None:
                from .scoped_permissions import grant_for
                if grant_for(principal,conv['account_ref'],conv['id'])!='read_write':
                    raise PermissionError('draft_scope_denied')
            elif principal.messenger_accounts is not None:
                raise PermissionError('draft_scope_denied')
            try:
                draft=store.draft(draft_id,user_id=user)
            except KeyError:
                return {'ok':True,'draft':{'state':'absent'}}
            if draft.conversation_id!=conv['id']:
                raise KeyError('draft_not_found')
            uploads=list(store.draft_media_ids(draft.id,user_id=user))
            for table in ('vk_web_files','max_web_files'):
                if store._table_exists(table):
                    uploads.extend(r['upload_id'] for r in store._connection.execute(
                        f'SELECT upload_id FROM {table} WHERE user_id=? AND draft_id=?',
                        (user,draft.id)))
            return {'ok':True,'draft':{'state':'present','id':draft.id,
                    'conversation_id':draft.conversation_id,'body':draft.body,
                    'status':draft.status,'receipt':draft.receipt or None,
                    'attachment_upload_ids':uploads}}
    except (PermissionError,KeyError,ValueError) as error:
        return {'ok':False,'error':str(error).strip("'")}
