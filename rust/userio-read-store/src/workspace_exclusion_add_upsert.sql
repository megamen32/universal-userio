INSERT INTO workspace_exclusions
    (user_id,conversation_id,source,reason,created_at,updated_at)
    VALUES (?,?,?,?,?,?)
    ON CONFLICT(user_id,conversation_id) DO UPDATE SET
    source=excluded.source,reason=excluded.reason,
    updated_at=excluded.updated_at
