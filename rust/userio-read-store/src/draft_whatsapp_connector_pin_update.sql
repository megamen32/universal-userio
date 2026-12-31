UPDATE drafts SET delivery_evidence_json=?1
WHERE user_id=?2 AND id=?3 AND status='sending'
AND delivery_attempt_generation=?4 AND body=?5
