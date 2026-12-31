SELECT id,source,account_ref,peer_id,conversation_kind
FROM main.conversations WHERE user_id=?1 AND id=?2
