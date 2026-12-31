SELECT d.status,d.body,d.delivery_attempt_generation,d.delivery_evidence_json,
c.source,c.account_ref,c.peer_id
FROM drafts d JOIN conversations c ON c.user_id=d.user_id
AND c.id=d.conversation_id WHERE d.user_id=?1 AND d.id=?2
