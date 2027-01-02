INSERT INTO main.workspace_exclusions
(user_id,conversation_id,source,reason,created_at,updated_at)
VALUES (?1,?2,?3,'importance triage feedback',?4,?4)
ON CONFLICT(user_id,conversation_id) DO UPDATE SET
reason=excluded.reason,updated_at=excluded.updated_at
