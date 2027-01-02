DELETE FROM drafts WHERE user_id=?1 AND id=?2 AND status NOT IN ('approved','sending','delivery_unknown')
