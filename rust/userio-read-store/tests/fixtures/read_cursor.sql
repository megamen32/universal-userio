CREATE TABLE phone_conversation_aliases (
    user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id)
);
CREATE TABLE messages (
    user_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL, direction TEXT NOT NULL,
    received_at REAL NOT NULL, deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id)
);
CREATE INDEX messages_conversation_idx ON messages(user_id,conversation_id,received_at);
INSERT INTO phone_conversation_aliases VALUES
    ('owner-a','old','canonical'), ('owner-a','chain','old'),
    ('owner-b','old','foreign'), ('owner-b','foreign-alias','canonical');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,direction,received_at,deleted_at) VALUES
    (11,'owner-a','phone','target','canonical','incoming',12.5,NULL),
    (12,'owner-a','phone','stale','old','outgoing',13.5,NULL),
    (13,'owner-a','phone','deleted','canonical','incoming',14.5,15.0),
    (14,'owner-a','phone','different','other','outgoing',16.5,NULL),
    (21,'owner-b','phone','target','foreign','outgoing',99.0,NULL),
    (22,'owner-b','phone','foreign-only','canonical','incoming',90.0,NULL);
