SELECT user_id,event_seq,request_id,status,feedback_label,feedback_actor,feedback_at,updated_at
FROM main.workspace_triage WHERE user_id=?1 AND event_seq=?2 AND request_id=?3 LIMIT 2
