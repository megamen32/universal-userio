UPDATE main.workspace_triage SET status='running',attempts=attempts+1,last_error=NULL,updated_at=?1
WHERE user_id=?2 COLLATE BINARY AND event_seq=?3 AND request_id=?4 COLLATE BINARY
