CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,
 created_at REAL NOT NULL,media_ids TEXT,outbox_receipt TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
 PRIMARY KEY(user_id,old_id));
INSERT INTO phone_conversation_aliases VALUES
 ('owner-a','old','canonical'),('owner-a','chain','old'),
 ('owner-b','old','foreign-canonical');
INSERT INTO drafts VALUES ('owner-b','same','foreign-canonical','fictional foreign',
 'proposed',1,'[]',NULL);
