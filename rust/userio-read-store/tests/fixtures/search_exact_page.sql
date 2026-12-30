CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,conversation_id TEXT,message_id TEXT,body TEXT,received_at REAL,deleted_at REAL,direction TEXT,provider_thread_id TEXT,provider_reply_to TEXT);
CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,message_rowid INTEGER,kind TEXT,text TEXT);
CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,is_explicit INTEGER,name TEXT,PRIMARY KEY(user_id,source,sender));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES
 ('fixture-a','same','telegram','Fictional 1','telegram:10','20','direct'),
 ('fixture-a','other','telegram','Fictional 2','telegram:20','21','direct'),
 ('fixture-a','mailbox','gmail:fixture','Fictional 3','gmail:fixture','m','direct'),
 ('fixture-a','matrix','matrix:fixture','Fictional 4','matrix:fixture','m','direct'),
 ('fixture-a','alias','telegram','Fictional 5','telegram:10','22','direct'),
 ('fixture-b','same','telegram','Foreign 1','telegram:10','20','direct');
INSERT INTO phone_conversation_aliases VALUES ('fixture-a','alias');
INSERT INTO messages(rowid,user_id,conversation_id,message_id,body,received_at,deleted_at,direction,provider_thread_id,provider_reply_to) VALUES
 (11,'fixture-a','same','m11','alpha beta',10,NULL,'in','',''),
 (12,'fixture-a','same','m12','alpha beta',10,NULL,'in','',''),
 (13,'fixture-a','other','m13','alpha beta',11,NULL,'in','',''),
 (14,'fixture-a','mailbox','m14','alpha beta',12,NULL,'in','',''),
 (15,'fixture-a','matrix','m15','alpha beta',13,NULL,'in','',''),
 (16,'fixture-a','same','deleted','alpha beta',99,99,'in','',''),
 (17,'fixture-a','alias','alias','alpha beta',99,NULL,'in','',''),
 (18,'fixture-b','same','foreign','alpha beta',999,NULL,'in','',''),
 (19,'fixture-a','same','alpha-only','alpha gamma',9,NULL,'in','','');
INSERT INTO search_documents VALUES
 (101,'fixture-a','same',11,'message','alpha beta'),
 (102,'fixture-a','same',12,'message','alpha beta'),
 (103,'fixture-a','other',13,'message','alpha beta'),
 (104,'fixture-a','mailbox',14,'message','alpha beta'),
 (105,'fixture-a','matrix',15,'message','alpha beta'),
 (106,'fixture-a','same',16,'message','alpha beta'),
 (107,'fixture-a','alias',17,'message','alpha beta'),
 (108,'fixture-b','same',18,'message','alpha beta'),
 (109,'fixture-a','same',19,'message','alpha gamma'),
 (110,'fixture-a','same',18,'message','alpha beta'),
 (111,'fixture-a','other',11,'message','alpha beta'),
 (112,'fixture-a','same',11,'contact','alpha beta');
INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;
