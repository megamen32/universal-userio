SELECT 1 FROM drafts d JOIN conversations c
  ON c.user_id=d.user_id AND c.id=d.conversation_id
WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4
  AND d.delivery_attempt_generation=?5 AND c.source='telegram'
  AND c.account_ref=?6 AND c.peer_id=?7
  AND d.status IN ('sending','delivery_unknown')
