UPDATE drafts SET status='rejected' WHERE user_id=?1 AND id=?2 AND status='proposed'
