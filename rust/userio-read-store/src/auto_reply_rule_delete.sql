DELETE FROM main.auto_reply_rules WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY
AND conversation_id=?3 COLLATE BINARY AND match_type=?4 COLLATE BINARY AND pattern=?5 COLLATE BINARY
AND flags=?6 COLLATE BINARY AND reply_text=?7 COLLATE BINARY AND enabled=?8
AND chatgpt_opt_in=?9 AND position=?10 AND created_at=?11 AND updated_at=?12
