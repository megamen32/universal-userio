SELECT browser_notified_at IS NOT NULL
FROM drafts WHERE user_id=?1 AND id=?2
