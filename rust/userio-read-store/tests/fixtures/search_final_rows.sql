CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,sender TEXT DEFAULT 'fixture message sender',received_at REAL,deleted_at REAL,direction TEXT,provider_thread_id TEXT,provider_reply_to TEXT,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,PRIMARY KEY(user_id,source,sender));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES
 ('owner-a','a','telegram','sender-a','acc-a','peer-a','direct'),
 ('owner-a','mail-a','gmail:fixture','mail-sender','acc-mail','peer-mail','direct'),
 ('owner-a','mail-b','email:fiction','email-sender','acc-mail2','peer','direct'),
 ('owner-a','matrix-a','matrix:fiction','matrix-sender','acc-matrix','peer','direct'),
 ('owner-a','vk-a','vk','vk-sender','acc-vk','vk-peer','group'),
 ('owner-a','old','telegram','old-sender','acc-a','old-peer','direct'),
 ('owner-a','other','telegram','other-sender','acc-a','other-peer','direct'),
 ('owner-b','a','telegram','sender-a','acc-b','peer-b','direct');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,received_at,deleted_at,direction,provider_thread_id,provider_reply_to) VALUES
 (10,'owner-a','telegram','m','a','text-a',10.25,NULL,'incoming',NULL,NULL),
 (11,'owner-a','gmail:fixture','mail','mail-a','mail text',11.5,NULL,'outgoing','thread','parent'),
 (12,'owner-a','email:fiction','mail','mail-b','other mail',12.5,NULL,'incoming',NULL,NULL),
 (13,'owner-a','matrix:fiction','matrix','matrix-a','matrix text',13.5,NULL,'incoming',NULL,NULL),
 (14,'owner-a','vk','vm','vk-a','vk text',14.5,NULL,'incoming',NULL,NULL),
 (15,'owner-a','telegram','old-m','old','alias stale',15.0,NULL,'incoming',NULL,NULL),
 (16,'owner-a','telegram','deleted','a','deleted text',16.0,99.0,'incoming',NULL,NULL),
 (17,'owner-a','telegram','wrong-conv','other','wrong conv',17.0,NULL,'incoming',NULL,NULL),
 (18,'owner-b','telegram','m','a','foreign text',18.0,NULL,'incoming',NULL,NULL),
 (19,'owner-a','vk','mixed','a','mixed source',19.0,NULL,'incoming',NULL,NULL),
 (20,'owner-a','telegram','contact','a','contact document',20.0,NULL,'incoming',NULL,NULL),
 (21,'owner-a','telegram','fresh','other','fresh text',21.0,NULL,'incoming',NULL,NULL);
INSERT INTO search_documents VALUES
 (1,'owner-a','a','message',10,'index'),
 (2,'owner-a','mail-a','message',11,'index'),
 (3,'owner-a','mail-b','message',12,'index'),
 (4,'owner-a','matrix-a','message',13,'index'),
 (5,'owner-a','vk-a','message',14,'index'),
 (6,'owner-a','old','message',15,'index'),
 (7,'owner-a','a','message',16,'index'),
 (8,'owner-a','a','message',17,'index'),
 (9,'owner-b','a','message',18,'index'),
 (10,'owner-a','a','message',19,'index'),
 (11,'owner-a','a','contact',20,'index'),
 (12,'owner-a','other','message',21,'index');
INSERT INTO search_profiles VALUES
 ('owner-a','a','fixture_user','First','Last','not-used'),
 ('owner-a','mail-a','','Mail','Profile','not-used'),
 ('owner-a','mail-b','fiction','', '', 'not-used'),
 ('owner-a','matrix-a','','','','fiction phone'),
 ('owner-b','a','foreign_user','Foreign','Person','not-used');
INSERT INTO contact_names VALUES
 ('owner-a','telegram','sender-a','Explicit name',1),
 ('owner-a','gmail:fixture','mail-sender','Implicit contact',0),
 ('owner-a','vk','chat:acc-vk:vk-peer','Scoped name',0),
 ('owner-a','vk','vk-sender','Unscoped implicit',0),
 ('owner-b','telegram','sender-a','Other owner name',1);
INSERT INTO phone_conversation_aliases VALUES
 ('owner-a','old','a'),('owner-b','other','a');
