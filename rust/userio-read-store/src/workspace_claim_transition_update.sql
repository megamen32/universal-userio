UPDATE main.workspace_claims
SET status=?1,lease_expires_at=?2,updated_at=?3,completed_at=?4,last_error=?5
WHERE user_id=?6 COLLATE BINARY AND event_seq=?7
