INSERT INTO workspace_triage_settings
   (user_id,enabled,threshold,min_confidence,revision,updated_at)
   VALUES (?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET
   enabled=excluded.enabled,threshold=excluded.threshold,
   min_confidence=excluded.min_confidence,
   revision=workspace_triage_settings.revision+1,
   updated_at=excluded.updated_at
