SELECT m.task_id,m.actor_id,m.account_ref,m.channel,m.version,
                   o.operation_id,o.mandate_version,o.operation_hash,o.operation_json,
                   o.status AS operation_status,c.operation_hash AS claim_hash,
                   c.binding_hash AS claim_binding_hash,d.id AS draft_id,d.body,
                   d.status AS draft_status,d.delivery_state,d.outbox_receipt,
                   q.id AS qualification_id,q.project_id,q.catalog_contact_id,
                   q.catalog_namespace,q.catalog_record_id,q.binding_hash,
                   q.account_ref AS qualification_account_ref,q.provider AS qualification_provider,
                   q.peer_id,q.conversation_id AS qualification_conversation_id,
                   cv.source AS conversation_provider,cv.account_ref AS conversation_account_ref,
                   cv.peer_id AS conversation_peer_id
            FROM drafts d
            JOIN task_mandate_draft_claims c ON c.user_id=d.user_id AND c.draft_id=d.id
            JOIN task_mandates m ON m.user_id=c.user_id AND m.id=c.mandate_id
            JOIN task_mandate_operations o ON o.user_id=c.user_id
                 AND o.mandate_id=c.mandate_id AND o.operation_id=c.operation_id
            JOIN task_contact_qualifications q ON q.user_id=c.user_id
                 AND q.id=c.qualification_id
            JOIN conversations cv ON cv.user_id=d.user_id AND cv.id=d.conversation_id
            WHERE d.user_id=? AND d.conversation_id=? AND d.status='approved'
              AND d.delivery_state='delivered' AND d.outbox_receipt=?
              AND lower(m.channel)='max' AND m.account_ref=?
              AND cv.source='max' AND cv.account_ref=m.account_ref
              AND cv.id=d.conversation_id AND cv.peer_id=q.peer_id
              AND q.account_ref=m.account_ref AND lower(q.provider)='max'
              AND q.conversation_id=d.conversation_id
              AND c.operation_hash=o.operation_hash
              AND c.binding_hash=q.binding_hash
              AND m.version=o.mandate_version
