INSERT INTO main.workspace_claims
(user_id,event_seq,worker_id,lease_token_hash,status,lease_expires_at,attempts,claimed_at,updated_at,completed_at,last_error)
VALUES(?1,?2,?3,?4,'claimed',?5,?6,?7,?7,NULL,NULL)
ON CONFLICT(user_id,event_seq) DO UPDATE SET
 worker_id=excluded.worker_id,lease_token_hash=excluded.lease_token_hash,
 status='claimed',lease_expires_at=excluded.lease_expires_at,attempts=excluded.attempts,
 claimed_at=excluded.claimed_at,updated_at=excluded.updated_at,completed_at=NULL,last_error=NULL
WHERE workspace_claims.status=?8 COLLATE BINARY AND workspace_claims.lease_expires_at=?9
 AND workspace_claims.attempts=excluded.attempts-1
 AND (workspace_claims.status='failed' OR
      (workspace_claims.status='claimed' AND workspace_claims.lease_expires_at<=excluded.claimed_at))
