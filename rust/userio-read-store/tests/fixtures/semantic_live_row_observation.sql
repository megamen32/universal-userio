CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,deleted_at REAL);
CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,message_rowid INTEGER,kind TEXT);
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,can_read INTEGER,enabled INTEGER,PRIMARY KEY(user_id,id));
INSERT INTO conversations VALUES
 ('fictional-owner','chat','telegram','account-a'),
 ('fictional-owner','alias','telegram','account-a'),
 ('fictional-owner','other','telegram','account-a'),
 ('fictional-owner','disabled','telegram','account-d'),
 ('fictional-owner','unbound','telegram',''),
 ('fictional-foreign','chat','telegram','account-a');
INSERT INTO phone_conversation_aliases VALUES ('fictional-owner','alias');
INSERT INTO provider_accounts VALUES
 ('fictional-owner','account-a',1,1),
 ('fictional-owner','account-d',1,0),
 ('fictional-foreign','account-a',1,1);
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,deleted_at) VALUES
 (10,'fictional-owner','telegram','m10','chat',char(9)||'Alpha'||char(28)||' beta'||char(160)||'gamma',NULL),
 (11,'fictional-foreign','telegram','m11','chat','Alpha beta gamma',NULL),
 (12,'fictional-owner','telegram','m12','chat','Alpha beta gamma',1),
 (13,'fictional-owner','telegram','m13','alias','Alpha beta gamma',NULL),
 (14,'fictional-owner','matrix','m14','chat','Alpha beta gamma',NULL),
 (15,'fictional-owner','telegram','m15','disabled','Alpha beta gamma',NULL),
 (16,'fictional-owner','telegram','m16','unbound','Alpha beta gamma',NULL),
 (17,'fictional-owner','telegram','m17','chat','Alpha beta gamma',NULL),
 (18,'fictional-owner','telegram','m18','other','Alpha beta gamma',NULL),
 (19,'fictional-owner','telegram','m19','chat','Alpha beta gamma',NULL),
 (20,'fictional-owner','telegram','m20','chat','Alpha beta gamma',NULL);
INSERT INTO search_documents VALUES
 (101,'fictional-owner','chat',10,'message'),
 (102,'fictional-foreign','chat',11,'message'),
 (103,'fictional-owner','chat',12,'message'),
 (104,'fictional-owner','alias',13,'message'),
 (105,'fictional-owner','chat',14,'message'),
 (106,'fictional-owner','disabled',15,'message'),
 (107,'fictional-owner','unbound',16,'message'),
 (108,'fictional-owner','chat',17,'contact'),
 (109,'fictional-owner','chat',18,'message'),
 (110,'fictional-owner','chat',20,'message'),
 (111,'fictional-owner','chat',20,'message');
