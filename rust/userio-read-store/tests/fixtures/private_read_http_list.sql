-- Entirely synthetic owner/account collision and actual workspace policy inputs.
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,identity_id TEXT,updated_at REAL,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,received_at REAL,direction TEXT,deleted_at REAL,provider_read INTEGER,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE telegram_read_state(user_id TEXT,account_ref TEXT,peer_id TEXT,unread_count INTEGER,unread_observed_at REAL,PRIMARY KEY(user_id,account_ref,peer_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,PRIMARY KEY(user_id,source,sender));
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,first_name TEXT,last_name TEXT,username TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
INSERT INTO conversations VALUES
 ('fixture-a','same','telegram','local','fixture-id',2,'telegram:10','20','direct'),
 ('fixture-a','other-account','telegram','local-other',NULL,98,'telegram:11','21','group'),
 ('fixture-b','same','telegram','foreign',NULL,900,'telegram:10','20','direct'),
 ('fixture-b','foreign-only','telegram','foreign-only',NULL,901,'telegram:999','22','direct');
INSERT INTO messages VALUES
 ('fixture-a','telegram','m','same','[image]',3,'incoming',NULL,NULL,NULL),
 ('fixture-a','telegram','earlier','same','actual fixture text 😀',1,'incoming',NULL,NULL,NULL),
 ('fixture-a','telegram','other','other-account','local other account',97,'incoming',NULL,NULL,NULL),
 ('fixture-b','telegram','m','same','foreign content',900,'incoming',NULL,NULL,NULL),
 ('fixture-b','telegram','other','foreign-only','foreign account content',901,'incoming',NULL,NULL,NULL);
INSERT INTO telegram_read_state VALUES ('fixture-a','telegram:10','20',2,3.5),('fixture-b','telegram:10','20',99,900.5);
INSERT INTO contact_names VALUES ('fixture-a','telegram','local','Fixture display',1),('fixture-b','telegram','foreign','Foreign display',1);
INSERT INTO workspace_chat_rules VALUES ('fixture-a','same','allow','fixture rule'),('fixture-b','same','ignore','foreign rule');
INSERT INTO user_preferences VALUES ('fixture-a','workspace_policy_revision','7',0),('fixture-b','workspace_policy_revision','99',0),('fixture-disabled','capability:read','0',0);
PRAGMA query_only=ON;
