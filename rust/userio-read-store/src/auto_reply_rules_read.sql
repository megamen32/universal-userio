SELECT id,conversation_id,match_type,pattern,flags,reply_text,position,enabled,chatgpt_opt_in
FROM main.auto_reply_rules WHERE user_id=?1 COLLATE BINARY ORDER BY position,id
