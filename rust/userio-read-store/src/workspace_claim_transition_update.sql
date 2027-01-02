UPDATE main.workspace_claims
SET status=?1,lease_expires_at=?2,updated_at=?3,completed_at=?4,last_error=?5
WHERE user_id=?6 COLLATE BINARY AND event_seq=?7
AND worker_id=?8 COLLATE BINARY AND lease_token_hash=?9 COLLATE BINARY
AND status=?10 COLLATE BINARY AND status='claimed' AND lease_expires_at=?11 AND lease_expires_at>?3
AND attempts=?12 AND claimed_at=?13 AND updated_at=?14
AND completed_at IS ?15 AND last_error IS ?16
