SELECT 1 FROM conversation_secretary_jobs WHERE user_id=?1 AND event_seq=?2 UNION ALL
SELECT 1 FROM workspace_triage WHERE user_id=?1 AND event_seq=?2 UNION ALL
SELECT 1 FROM workspace_claim_log WHERE user_id=?1 AND event_seq=?2 UNION ALL
SELECT 1 FROM workspace_claims WHERE user_id=?1 AND event_seq=?2 LIMIT 1
