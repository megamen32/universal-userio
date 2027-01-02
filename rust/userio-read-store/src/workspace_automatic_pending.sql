SELECT e.seq,e.conversation_id,e.queued_at,wc.status,wc.lease_expires_at
FROM main.workspace_events e LEFT JOIN main.workspace_claims wc
  ON wc.user_id=e.user_id AND wc.event_seq=e.seq
JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
WHERE e.user_id=?1 COLLATE BINARY AND e.seq>?2 AND e.eligible=1
  AND (?3=0 OR e.source!='telegram' OR c.conversation_kind='direct')
  AND (wc.event_seq IS NULL OR wc.status='failed'
       OR (wc.status='claimed' AND wc.lease_expires_at<=?4))
ORDER BY e.seq LIMIT 1000
