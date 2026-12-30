PRAGMA foreign_keys=ON;
CREATE TABLE drafts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
    outbox_receipt TEXT NOT NULL,PRIMARY KEY(user_id,id)
);
CREATE TABLE workspace_triage (
    user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,draft_ids_json TEXT NOT NULL,
    selected_draft_id TEXT,send_state TEXT NOT NULL,PRIMARY KEY(user_id,event_seq)
);
CREATE TABLE draft_context_snapshots (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,context_json TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
);
CREATE TABLE draft_reply_origins (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,account_ref TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
);
CREATE TABLE fixture_parent(id INTEGER PRIMARY KEY);
CREATE TABLE fixture_child(parent_id INTEGER NOT NULL,
    FOREIGN KEY(parent_id) REFERENCES fixture_parent(id) DEFERRABLE INITIALLY DEFERRED);
INSERT INTO drafts VALUES
    ('owner-a','old-other','old-chat','old body','proposed',40000,'old receipt'),
    ('owner-b','fixture-draft','foreign-chat','foreign body','proposed',40000,'foreign receipt');
INSERT INTO workspace_triage VALUES
    ('owner-a',1,'["old-other","fixture-draft"]','old-other','none'),
    ('owner-b',1,'["fixture-draft"]','fixture-draft','none');
INSERT INTO draft_context_snapshots SELECT user_id,id,'fixture-context' FROM drafts;
INSERT INTO draft_reply_origins SELECT user_id,id,'fixture-account' FROM drafts;
