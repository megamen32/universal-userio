SELECT user_id,id,conversation_id,body,status,outbox_receipt,media_ids FROM drafts WHERE user_id=?1 AND id=?2
