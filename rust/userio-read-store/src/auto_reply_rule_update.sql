UPDATE main.auto_reply_rules SET conversation_id=?1,match_type=?2,pattern=?3,
flags=?4,reply_text=?5,enabled=?6,chatgpt_opt_in=?7,position=?8,updated_at=?9
WHERE user_id=?10 COLLATE BINARY AND id=?11 COLLATE BINARY
AND conversation_id=?12 COLLATE BINARY AND match_type=?13 COLLATE BINARY AND pattern=?14 COLLATE BINARY
AND flags=?15 COLLATE BINARY AND reply_text=?16 COLLATE BINARY AND enabled=?17
AND chatgpt_opt_in=?18 AND position=?19 AND created_at=?20 AND updated_at=?21
