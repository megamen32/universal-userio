CREATE TABLE phone_conversation_aliases (
    user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id)
);
CREATE TABLE conversations (
    user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,account_ref TEXT NOT NULL,
    PRIMARY KEY(user_id,id)
);
CREATE TABLE messages (
    user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,direction TEXT NOT NULL,received_at REAL NOT NULL,
    seen_at REAL,deleted_at REAL,provider_read INTEGER,
    PRIMARY KEY(user_id,source,message_id)
);
CREATE INDEX messages_conversation_idx ON messages(user_id,conversation_id,received_at);
INSERT INTO conversations VALUES
    ('owner-a','canonical','sms','sms:account-a'),
    ('owner-a','other','sms','sms:account-b'),
    ('owner-a','telegram-chat','telegram','telegram:account-a'),
    ('owner-b','canonical','sms','sms:account-a');
INSERT INTO phone_conversation_aliases VALUES
    ('owner-a','old','canonical'), ('owner-a','chain','old'),
    ('owner-b','old','canonical');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,direction,received_at,seen_at,deleted_at) VALUES
    (1,'owner-a','sms','m1','canonical','incoming',1,NULL,NULL),
    (2,'owner-a','sms','m2','canonical','incoming',2,NULL,NULL),
    (3,'owner-a','sms','m3','canonical','incoming',2,NULL,NULL),
    (4,'owner-a','sms','outgoing','canonical','outgoing',1,NULL,NULL),
    (5,'owner-a','sms','deleted','canonical','incoming',1,NULL,4),
    (6,'owner-a','sms','seen','canonical','incoming',1,5,NULL),
    (7,'owner-a','sms','later','canonical','incoming',3,NULL,NULL),
    (8,'owner-a','sms','other-only','other','incoming',1,NULL,NULL),
    (9,'owner-a','telegram','telegram-msg','telegram-chat','incoming',1,NULL,NULL),
    (11,'owner-b','sms','m2','canonical','incoming',2,NULL,NULL);
UPDATE messages SET provider_read=0 WHERE rowid IN (1,2,3,7);
UPDATE messages SET provider_read=1 WHERE rowid=6;
