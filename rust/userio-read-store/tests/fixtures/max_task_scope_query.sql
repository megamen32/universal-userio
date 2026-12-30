SELECT DISTINCT m.task_id,m.actor_id,m.account_ref,m.channel,m.version,
                   o.mandate_version,d.conversation_id,q.project_id,q.catalog_contact_id,
                   q.catalog_namespace,q.catalog_record_id
            FROM task_mandate_draft_claims c
            JOIN task_mandates m ON m.user_id=c.user_id AND m.id=c.mandate_id
            JOIN task_mandate_operations o ON o.user_id=c.user_id
                 AND o.mandate_id=c.mandate_id AND o.operation_id=c.operation_id
            JOIN task_contact_qualifications q ON q.user_id=c.user_id
                 AND q.id=c.qualification_id
            JOIN drafts d ON d.user_id=c.user_id AND d.id=c.draft_id
            WHERE c.user_id=? AND d.conversation_id=?
              AND m.account_ref=? AND lower(m.channel)=lower(?)
              AND c.operation_hash=o.operation_hash
              AND c.binding_hash=q.binding_hash
              AND m.version=o.mandate_version
              AND q.account_ref=m.account_ref AND lower(q.provider)=lower(m.channel)
              AND q.conversation_id=d.conversation_id
