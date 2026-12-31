INSERT INTO workspace_chat_rules
    (user_id,conversation_id,action,reason,created_at,updated_at)
    VALUES (?,?,?,?,?,?) ON CONFLICT(user_id,conversation_id) DO UPDATE SET
    action=excluded.action,reason=excluded.reason,updated_at=excluded.updated_at
