CREATE TABLE drafts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
    outbox_receipt TEXT NOT NULL,PRIMARY KEY(user_id,id)
);
CREATE TABLE conversations (
    user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
    identity_id TEXT,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,PRIMARY KEY(user_id,id)
);
CREATE TABLE contact_names (
    user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,name TEXT NOT NULL,
    PRIMARY KEY(user_id,source,sender)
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
CREATE TABLE user_preferences (
    user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
    PRIMARY KEY(user_id,key)
);
INSERT INTO conversations VALUES
    ('owner-a','max-chat','max','raw max sender','identity-max','max:account','peer-max'),
    ('owner-a','telegram-chat','telegram','raw tg sender',NULL,'telegram:account','peer-tg'),
    ('owner-a','phone-chat','phone','raw phone sender','identity-phone','','peer-phone'),
    ('owner-a','no-name','gmail','raw gmail sender',NULL,'gmail:account','peer-gmail'),
    ('owner-b','max-chat','max','foreign max sender',NULL,'max:account','peer-max');
INSERT INTO contact_names VALUES
    ('owner-a','max','raw max sender','wrong raw max name'),
    ('owner-a','max','chat:max:account:peer-max','exact chat key'),
    ('owner-a','telegram','raw tg sender','telegram name'),
    ('owner-a','phone','raw phone sender','raw fallback name'),
    ('owner-b','max','chat:max:account:peer-max','foreign name');
INSERT INTO drafts VALUES
    ('owner-a','newest','max-chat','fixture <b>unsent</b> body','proposed',299000,'private fixture receipt'),
    ('owner-a','second','telegram-chat','fixture Unicode 本文','proposed',298000,'receipt-omitted'),
    ('owner-a','third','phone-chat','fixture phone body','proposed',297000,''),
    ('owner-a','fourth','no-name','fixture no name','proposed',296000,''),
    ('owner-a','protected','telegram-chat','old protected body','proposed',40000,''),
    ('owner-a','expired','telegram-chat','old expired body','proposed',40800,''),
    ('owner-a','orphan','missing-chat','unjoined body','proposed',299999,''),
    ('owner-a','approved','max-chat','approved body','approved',299999,'approved receipt'),
    ('owner-a','sending','max-chat','sending body','sending',299999,''),
    ('owner-b','newest','max-chat','foreign unsent body','proposed',299999,'foreign receipt'),
    ('owner-b','expired','max-chat','foreign old body','proposed',40000,'foreign old receipt');
INSERT INTO workspace_triage VALUES
    ('owner-a',1,'["expired","second"]','expired','none'),
    ('owner-a',2,'["protected"]','protected','sending'),
    ('owner-b',1,'["expired"]','expired','none');
INSERT INTO draft_context_snapshots SELECT user_id,id,'fixture-context' FROM drafts;
INSERT INTO draft_reply_origins SELECT user_id,id,'fixture-account' FROM drafts;
