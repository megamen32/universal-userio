UPDATE main.post_ingress_listener_queue SET auto_reply_done_at=?1
WHERE user_id=?2 COLLATE BINARY AND source=?3 COLLATE BINARY
AND account_ref=?4 COLLATE BINARY AND message_id=?5 COLLATE BINARY
AND conversation_id=?6 COLLATE BINARY AND created_at=?7
AND auto_reply_done_at IS NULL
