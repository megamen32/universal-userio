INSERT INTO main.user_preferences(user_id,key,value,updated_at)
VALUES (?1,'workspace_policy_revision','1',?2)
ON CONFLICT(user_id,key) DO UPDATE SET
value=CAST(CAST(value AS INTEGER)+1 AS TEXT),updated_at=excluded.updated_at
