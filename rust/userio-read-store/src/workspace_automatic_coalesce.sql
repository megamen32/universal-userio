INSERT INTO main.workspace_claims
(user_id,event_seq,worker_id,lease_token_hash,status,lease_expires_at,attempts,claimed_at,updated_at,completed_at,last_error)
VALUES(?1,?2,'batch','','completed',?3,0,?3,?3,?3,?4)
