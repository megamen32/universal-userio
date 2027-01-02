SELECT user_id,enabled,threshold,min_confidence,revision,updated_at
FROM main.workspace_triage_settings WHERE user_id=?1
