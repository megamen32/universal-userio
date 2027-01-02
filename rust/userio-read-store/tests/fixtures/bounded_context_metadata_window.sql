CREATE TABLE conversations(user_id TEXT,id TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,direction TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL,
 PRIMARY KEY(user_id,source,message_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
 PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES ('fictional-a','canonical'),('fictional-a','old'),('fictional-b','canonical');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,direction,received_at,deleted_at) VALUES
 (1,'fictional-a','local','first','canonical','incoming',1,NULL),
 (2,'fictional-a','local','second','canonical','outgoing',2,NULL),
 (3,'fictional-a','local','anchor','canonical','incoming',3,4),
 (4,'fictional-a','local','ambiguous','canonical','incoming',3,NULL),
 (5,'fictional-a','other','ambiguous','canonical','outgoing',3,NULL),
 (6,'fictional-a','local','deleted','canonical','incoming',100,101),
 (7,'fictional-a','local','last','canonical','incoming',4,NULL),
 (8,'fictional-a','local','old-first','old','incoming',10,NULL),
 (9,'fictional-a','local','old-last','old','outgoing',11,NULL),
 (10,'fictional-b','local','foreign','canonical','incoming',900,NULL);
INSERT INTO phone_conversation_aliases VALUES ('fictional-a','old','canonical'),('fictional-a','chain','old');
