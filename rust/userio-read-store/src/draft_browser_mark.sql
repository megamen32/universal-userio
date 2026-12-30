UPDATE drafts SET browser_notified_at=?1
WHERE user_id=?2 AND id=?3 AND status='proposed'
  AND browser_notified_at IS NULL
