CREATE TABLE drafts (
    user_id TEXT NOT NULL, id TEXT NOT NULL, conversation_id TEXT NOT NULL,
    body TEXT NOT NULL, status TEXT NOT NULL, outbox_receipt TEXT,
    browser_notified_at REAL, PRIMARY KEY(user_id,id)
);
INSERT INTO drafts VALUES
 ('owner-a','same','chat-a','fictional A','proposed',NULL,NULL),
 ('owner-a','seen','chat-a','fictional B','proposed',NULL,0),
 ('owner-a','approved','chat-a','fictional C','approved','fixture-receipt',NULL),
 ('owner-a','rejected','chat-a','fictional D','rejected',NULL,NULL),
 ('owner-a','pending-receipt','chat-a','fictional E','proposed','fixture-receipt',NULL),
 ('owner-b','same','chat-b','fictional foreign','proposed',NULL,1),
 ('owner-b','foreign-only','chat-b','fictional foreign','proposed',NULL,NULL);
