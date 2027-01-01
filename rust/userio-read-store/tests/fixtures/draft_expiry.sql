CREATE TABLE drafts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
    PRIMARY KEY(user_id,id)
);
CREATE TABLE workspace_triage (
    user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,draft_ids_json TEXT NOT NULL DEFAULT '[]',
    selected_draft_id TEXT,send_state TEXT NOT NULL DEFAULT 'none',
    PRIMARY KEY(user_id,event_seq)
);
CREATE TABLE draft_context_snapshots (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,context_json TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
);
CREATE TABLE draft_reply_origins (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,account_ref TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
);
INSERT INTO drafts VALUES
    ('owner-a','old','proposed',40000),
    ('owner-a','boundary','proposed',40800),
    ('owner-a','fresh','proposed',40801),
    ('owner-a','protected-sending','proposed',40000),
    ('owner-a','protected-sent','proposed',40000),
    ('owner-a','sending','sending',40000),
    ('owner-a','sent','sent',40000),
    ('owner-a','uncertain','uncertain',40000),
    ('owner-a','approved','approved',40000),
    ('owner-a','rejected','rejected',40000),
    ('owner-b','old','proposed',40000);
INSERT INTO workspace_triage VALUES
    ('owner-a',1,'["old","fresh","boundary","old","éclair"]','old','none'),
    ('owner-a',2,'["protected-sending","old"]','protected-sending','sending'),
    ('owner-a',3,'["protected-sent","boundary"]','protected-sent','sent'),
    ('owner-a',4,'[ "fresh" ]','fresh','none'),
    ('owner-a',5,'["boundary","fresh"]','fresh','none'),
    ('owner-b',1,'["old"]','old','none');
INSERT INTO draft_context_snapshots SELECT user_id,id,'fixture-context' FROM drafts;
INSERT INTO draft_reply_origins SELECT user_id,id,'fixture-account' FROM drafts;
