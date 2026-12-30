SELECT id, conversation_id, body, status, COALESCE(outbox_receipt, '')
FROM drafts
WHERE user_id=?1 AND id=?2 AND status='proposed'
  AND browser_notified_at IS NULL
