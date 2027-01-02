CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,received_at REAL NOT NULL,direction TEXT NOT NULL,deleted_at REAL,
 PRIMARY KEY(user_id,source,message_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
 PRIMARY KEY(user_id,old_id));
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,received_at,direction,deleted_at) VALUES
 (10,'fictional-a','local','anchor','canonical',10,'incoming',11),
 (11,'fictional-a','local','out-11','canonical',10,'outgoing',NULL),
 (12,'fictional-a','local','out-12','canonical',11,'outgoing',NULL),
 (13,'fictional-a','local','out-13','canonical',12,'outgoing',NULL),
 (14,'fictional-a','local','out-14','canonical',13,'outgoing',NULL),
 (15,'fictional-a','local','out-15','canonical',14,'outgoing',NULL),
 (16,'fictional-a','other','out-16','canonical',15,'outgoing',NULL),
 (17,'fictional-a','local','out-17','canonical',15,'outgoing',NULL),
 (18,'fictional-a','local','deleted-out','canonical',100,'outgoing',101),
 (19,'fictional-a','local','incoming-later','canonical',200,'incoming',NULL),
 (20,'fictional-a','local','ambiguous','canonical',1,'incoming',NULL),
 (21,'fictional-a','other','ambiguous','canonical',2,'incoming',NULL),
 (22,'fictional-a','local','old-anchor','old',20,'incoming',NULL),
 (23,'fictional-a','local','old-out','old',21,'outgoing',NULL),
 (24,'fictional-b','local','anchor','canonical',900,'incoming',NULL),
 (25,'fictional-b','local','foreign-out','canonical',901,'outgoing',NULL);
INSERT INTO phone_conversation_aliases VALUES
 ('fictional-a','old','canonical'),('fictional-a','chain','old'),('fictional-b','foreign-alias','canonical');
