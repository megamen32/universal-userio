INSERT INTO workspace_policy_defaults
    (user_id,conversation_kind,enabled,updated_at) VALUES (?,?,?,?)
    ON CONFLICT(user_id,conversation_kind) DO UPDATE SET
    enabled=excluded.enabled,updated_at=excluded.updated_at
