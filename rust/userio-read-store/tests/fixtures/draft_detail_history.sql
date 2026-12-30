ALTER TABLE drafts ADD COLUMN body TEXT NOT NULL DEFAULT 'fictional body';
ALTER TABLE drafts ADD COLUMN created_at REAL NOT NULL DEFAULT 100;
ALTER TABLE drafts ADD COLUMN sending_at REAL;
ALTER TABLE drafts ADD COLUMN delivery_state TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE drafts ADD COLUMN delivery_attempts INTEGER NOT NULL DEFAULT 2;
ALTER TABLE drafts ADD COLUMN delivery_next_check_at REAL;
ALTER TABLE drafts ADD COLUMN delivery_last_checked_at REAL;
ALTER TABLE drafts ADD COLUMN delivery_reason TEXT NOT NULL DEFAULT 'fixture';
CREATE TABLE draft_context_snapshots(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,conversation_id TEXT NOT NULL,context_json TEXT NOT NULL,PRIMARY KEY(user_id,draft_id));
