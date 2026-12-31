INSERT INTO workspace_chat_rules
    (user_id,conversation_id,action,reason,created_at,updated_at)
    VALUES (?,?,'ignore',?,?,?) ON CONFLICT(user_id,conversation_id) DO UPDATE SET
    action='ignore',reason=excluded.reason,updated_at=excluded.updated_at
