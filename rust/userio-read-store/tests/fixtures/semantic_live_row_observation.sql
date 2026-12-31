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

-- Additional fictional display/policy schema for same-snapshot hit tests.
ALTER TABLE conversations ADD COLUMN sender TEXT NOT NULL DEFAULT 'Fictional chat';
ALTER TABLE conversations ADD COLUMN peer_id TEXT NOT NULL DEFAULT 'fictional-peer';
ALTER TABLE conversations ADD COLUMN conversation_kind TEXT NOT NULL DEFAULT 'group';
ALTER TABLE messages ADD COLUMN sender TEXT NOT NULL DEFAULT 'Fictional author';
ALTER TABLE messages ADD COLUMN received_at REAL NOT NULL DEFAULT 10;
ALTER TABLE messages ADD COLUMN direction TEXT NOT NULL DEFAULT 'incoming';
ALTER TABLE messages ADD COLUMN provider_thread_id TEXT NOT NULL DEFAULT '';
ALTER TABLE messages ADD COLUMN provider_reply_to TEXT NOT NULL DEFAULT '';
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,PRIMARY KEY(user_id,source,sender));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,provider_ref TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL DEFAULT 0,PRIMARY KEY(user_id,key));
INSERT INTO user_preferences(user_id,key,value) VALUES
 ('fictional-owner','capability:read','1'),('fictional-owner','capability:download','0'),
 ('fictional-foreign','capability:read','0'),('fictional-foreign','capability:download','1');
INSERT INTO workspace_chat_rules VALUES('fictional-owner','chat','ignore','fictional rule');
CREATE TABLE settings(key TEXT,value TEXT);
CREATE TABLE users(id TEXT,username TEXT,role TEXT);
INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
INSERT INTO users VALUES('fictional-owner','fictional display','owner'),('fictional-foreign','fictional foreign','owner');
