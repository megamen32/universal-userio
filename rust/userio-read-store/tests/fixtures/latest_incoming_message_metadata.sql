CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,direction TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
    PRIMARY KEY(user_id,old_id));
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,direction,received_at,deleted_at) VALUES
 (1,'fictional-a','local','older','canonical','incoming',10,NULL),
 (2,'fictional-a','local','first-tie','canonical','incoming',20,NULL),
 (3,'fictional-a','other','latest-tie','canonical','incoming',20,NULL),
 (4,'fictional-a','local','outgoing-later','canonical','outgoing',100,NULL),
 (5,'fictional-a','local','deleted-later','canonical','incoming',200,201),
 (6,'fictional-a','local','old-only','old','incoming',300,NULL),
 (7,'fictional-a','local','only-outgoing','only-outgoing','outgoing',400,NULL),
 (8,'fictional-b','local','foreign-latest','canonical','incoming',900,NULL);
INSERT INTO phone_conversation_aliases VALUES
 ('fictional-a','old','canonical'),('fictional-a','chain','old'),('fictional-b','foreign-alias','canonical');
