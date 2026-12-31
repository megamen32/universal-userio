INSERT INTO main.workspace_chat_rules
(user_id,conversation_id,action,reason,created_at,updated_at)
VALUES (?1,?2,'ignore','importance triage feedback',?3,?3)
ON CONFLICT(user_id,conversation_id) DO UPDATE SET
action=excluded.action,reason=excluded.reason,updated_at=excluded.updated_at
