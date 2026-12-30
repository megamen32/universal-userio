CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,sender TEXT,received_at REAL,deleted_at REAL,direction TEXT,provider_thread_id TEXT,provider_reply_to TEXT,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,PRIMARY KEY(user_id,source,sender));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
INSERT INTO conversations VALUES
 ('fixture-owner','chat','telegram','Fictional group','telegram:a','42','group'),
 ('fixture-owner','mail','gmail:fixture','Fictional mail','gmail:fixture','mail-peer','direct'),
 ('fixture-owner','other','telegram','Fictional other','telegram:b','43','direct'),
 ('fixture-owner','old','telegram','Fictional alias','telegram:a','44','direct'),
 ('other-owner','chat','telegram','Foreign fictional chat','telegram:a','42','group');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,deleted_at,direction,provider_thread_id,provider_reply_to) VALUES
 (10,'fixture-owner','telegram','telegram:a|42:1','chat','Alpha beta','Élodie',10,NULL,'outgoing','thread',''),
 (11,'fixture-owner','telegram','telegram:a|42:2','chat','alpha gamma','Other author',10,NULL,'incoming','',''),
 (12,'fixture-owner','gmail:fixture','mail-id','mail','<div>Alpha &amp; visible<span hidden>omit</span></div>','Mailbox',12,NULL,'incoming','',''),
 (13,'fixture-owner','telegram','telegram:b|43:3','other','alpha beta','Other',13,NULL,'incoming','',''),
 (14,'fixture-owner','telegram','telegram:a|42:stale','chat','fresh text','New author',14,NULL,'incoming','',''),
 (15,'fixture-owner','telegram','telegram:a|42:deleted','chat','alpha beta','Other',99,98,'incoming','',''),
 (16,'fixture-owner','telegram','telegram:a|44:old','old','alpha beta','Other',99,NULL,'incoming','',''),
 (17,'other-owner','telegram','telegram:a|42:1','chat','alpha beta','Foreign',999,NULL,'incoming','',''),
 (18,'fixture-owner','gmail:fixture','invalid-html','mail','<div>unsupported &notin;</div>','Mailbox',15,NULL,'incoming','','');
INSERT INTO search_documents VALUES
 (101,'fixture-owner','chat','message',10,'alpha beta élodie'),
 (102,'fixture-owner','chat','message',11,'alpha gamma other author'),
 (103,'fixture-owner','mail','message',12,'div alpha amp visible span hidden omit span div mailbox'),
 (104,'fixture-owner','other','message',13,'alpha beta other'),
 (105,'fixture-owner','chat','message',14,'alpha stale former author'),
 (106,'fixture-owner','chat','message',15,'alpha beta other'),
 (107,'fixture-owner','old','message',16,'alpha beta other'),
 (108,'other-owner','chat','message',17,'alpha beta foreign'),
 (109,'fixture-owner','mail','message',18,'div unsupported notin div mailbox');
INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;
INSERT INTO phone_conversation_aliases VALUES ('fixture-owner','old','chat');
INSERT INTO search_profiles VALUES
 ('fixture-owner','chat','fiction_group','Fictional','Profile',''),
 ('fixture-owner','mail','','Mail','Profile',''),
 ('other-owner','chat','foreign_profile','Foreign','Profile','');
INSERT INTO contact_names VALUES ('fixture-owner','telegram','Fictional group','Explicit group',1);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref) VALUES
 ('fixture-owner','telegram','telegram:a|42:1',0,'telegram_routing','','','{"author_id":77,"author_name":"Fictional Author","reply_to_msg_id":31,"forum_topic":true}'),
 ('fixture-owner','telegram','telegram:a|42:1',1,'telegram_routing','','','{"author_name":"Ignored"}'),
 ('other-owner','telegram','telegram:a|42:1',0,'telegram_routing','','','{"author_name":"Foreign Author"}');
