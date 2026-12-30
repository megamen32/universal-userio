CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,body TEXT,received_at REAL,deleted_at REAL,direction TEXT,provider_thread_id TEXT,provider_reply_to TEXT);
CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,message_rowid INTEGER,kind TEXT,text TEXT);
CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,is_explicit INTEGER,name TEXT,PRIMARY KEY(user_id,source,sender));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES
 ('fixture-a','same','telegram','Synthetic A','telegram:10','20','direct'),
 ('fixture-a','other','telegram','Synthetic B','telegram:20','21','direct'),
 ('fixture-a','mailbox','gmail:fixture','Synthetic C','gmail:fixture','m','direct'),
 ('fixture-a','matrix','matrix:fixture','Synthetic D','matrix:fixture','m','direct'),
 ('fixture-a','alias','telegram','Synthetic E','telegram:10','22','direct'),
 ('fixture-b','same','telegram','Foreign synthetic','telegram:10','20','direct');
INSERT INTO phone_conversation_aliases VALUES ('fixture-a','alias');
INSERT INTO messages(rowid,user_id,conversation_id,source,message_id,body,received_at,deleted_at,direction,provider_thread_id,provider_reply_to) VALUES
 (11,'fixture-a','same','telegram','m11','synthetic',1,NULL,'in','',''),
 (12,'fixture-a','same','telegram','m12','synthetic',2,NULL,'in','',''),
 (13,'fixture-a','other','telegram','m13','synthetic',3,NULL,'in','',''),
 (14,'fixture-a','mailbox','gmail:fixture','m14','synthetic',4,NULL,'in','',''),
 (15,'fixture-a','matrix','matrix:fixture','m15','synthetic',5,NULL,'in','',''),
 (16,'fixture-a','same','telegram','deleted','synthetic',99,99,'in','',''),
 (17,'fixture-a','alias','telegram','alias','synthetic',99,NULL,'in','',''),
 (18,'fixture-b','same','telegram','foreign','synthetic',999,NULL,'in','',''),
 (19,'fixture-a','same','telegram','no-match','synthetic',9,NULL,'in','',''),
 (20,'fixture-a','same','matrix','corrupt-source','synthetic',9,NULL,'in','','');
INSERT INTO search_documents VALUES
 (101,'fixture-a','same',11,'message','alphanum beta'),
 (102,'fixture-a','same',12,'message','alphanum beta'),
 (103,'fixture-a','other',13,'message','alphaxxx'),
 (104,'fixture-a','mailbox',14,'message','alpha num'),
 (105,'fixture-a','matrix',15,'message','numeral alp'),
 (106,'fixture-a','same',16,'message','alphanum beta'),
 (107,'fixture-a','alias',17,'message','alphanum beta'),
 (108,'fixture-b','same',18,'message','alphanum beta'),
 (109,'fixture-a','same',19,'message','unrelated'),
 (110,'fixture-a','same',18,'message','alphanum beta'),
 (111,'fixture-a','other',11,'message','alphanum beta'),
 (112,'fixture-a','same',11,'contact','alphanum beta'),
 (113,'fixture-a','same',20,'message','alphanum beta');
INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;
