UPDATE workspace_triage SET feedback_label=?,feedback_actor=?,feedback_at=?,updated_at=?
    WHERE user_id=? AND event_seq=? AND request_id=? AND status='completed'
