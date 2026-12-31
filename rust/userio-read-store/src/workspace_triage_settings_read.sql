SELECT enabled,threshold,min_confidence,revision,updated_at
FROM main.workspace_triage_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2
