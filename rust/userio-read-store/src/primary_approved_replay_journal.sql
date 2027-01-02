SELECT d.outbox_receipt,d.approved_at,d.delivery_attempt_generation
FROM main.drafts d JOIN main.conversations c
ON d.user_id=c.user_id AND d.conversation_id=c.id
WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4
  AND d.status='approved' AND d.delivery_state='delivered' AND d.approved_at IS NOT NULL
  AND d.outbox_receipt IS NOT NULL AND d.sending_at IS NULL AND d.schedule_date IS NULL
  AND c.source=?5 AND c.account_ref=?6 AND c.peer_id=?7
  AND c.route_id IS NOT NULL AND c.route_id<>''
