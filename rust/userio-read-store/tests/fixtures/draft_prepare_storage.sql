PRAGMA foreign_keys = ON;
CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,
    account_ref TEXT NOT NULL,source TEXT NOT NULL,PRIMARY KEY(user_id,id));
CREATE TABLE drafts(user_id TEXT NOT NULL,id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL,
    created_at REAL NOT NULL,outbox_receipt TEXT,media_ids TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY(user_id,id));
INSERT INTO conversations VALUES ('fictional-owner','fixture-chat','fixture-account','fixture');
