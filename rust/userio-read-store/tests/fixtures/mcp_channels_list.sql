CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,identity_id TEXT,
               updated_at REAL,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
             CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,
               received_at REAL,direction TEXT,deleted_at REAL,provider_read INTEGER,seen_at REAL,
               PRIMARY KEY(user_id,source,message_id));
             CREATE TABLE telegram_read_state(user_id TEXT,account_ref TEXT,peer_id TEXT,unread_count INTEGER,
               unread_observed_at REAL,PRIMARY KEY(user_id,account_ref,peer_id));
             CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,
               PRIMARY KEY(user_id,source,sender));
             CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,first_name TEXT,last_name TEXT,
               username TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
             CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
               PRIMARY KEY(user_id,id));
             CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
               PRIMARY KEY(user_id,old_id));
             INSERT INTO conversations VALUES
               ('a','t-old','telegram','sender-a',NULL,1000,'telegram:10','20'),
               ('a','t-new','telegram','sender-b','identity',1,'telegram:11','20'),
               ('a','saved','telegram','saved-name',NULL,2,'telegram:10','10'),
               ('a','mail','mail','mail',NULL,3,'mail:a','mail'),
               ('a','gmail','gmail:fixture','gmail',NULL,4,'gmail:a','gmail'),
               ('a','matrix','matrix:fixture','matrix',NULL,5,'matrix:a','matrix'),
               ('a','phone','phone','phone',NULL,6,'phone:a','person'),
               ('a','old-phone','phone','old',NULL,7,'phone:a','person'),
               ('a','blank','sms','',NULL,8,'sms:a',''),
               ('b','t-old','telegram','foreign',NULL,1,'telegram:10','20');
             INSERT INTO messages VALUES
               ('a','telegram','t1','t-old','old preview',10,'incoming',NULL,NULL,NULL),
               ('a','telegram','t2','t-new','prior same tick',30,'incoming',NULL,1,NULL),
               ('a','telegram','t3','t-new','latest same tick 😀',30,'outgoing',NULL,NULL,NULL),
               ('a','telegram','t4','t-new','deleted',999,'incoming',1,NULL,NULL),
               ('a','telegram','t5','saved','saved',20,'incoming',NULL,0,1),
               ('a','mail','m1','mail','mail',12,'incoming',NULL,NULL,1),
               ('a','gmail:fixture','g1','gmail','gmail',14,'incoming',NULL,NULL,NULL),
               ('a','matrix:fixture','x1','matrix','matrix',15,'incoming',NULL,NULL,NULL),
               ('a','phone','p1','phone','phone',16,'incoming',NULL,NULL,NULL),
               ('a','phone','p2','old-phone','excluded',1000,'incoming',NULL,NULL,NULL),
               ('b','telegram','foreign','t-old','foreign',5000,'incoming',NULL,NULL,NULL);
             INSERT INTO phone_conversation_aliases VALUES ('a','old-phone','phone'),('b','t-old','foreign');
             INSERT INTO telegram_read_state VALUES ('a','telegram:10','20',77,11),('b','telegram:11','20',999,5000);
             INSERT INTO contact_names VALUES ('a','telegram','sender-a','Explicit',1),
               ('a','telegram','sender-b','Legacy non-explicit',0),('a','phone','chat:phone:a:person','Phone person',1),
               ('b','telegram','sender-b','Foreign name',1);
             INSERT INTO search_profiles VALUES ('a','t-old','Profile','Wins only without explicit','handle',''),
               ('a','t-new','Profile','Name','handle',''),('b','t-new','Foreign','Profile','bad','');
             INSERT INTO provider_accounts VALUES ('a','telegram:20','telegram','Linked fallback');

-- Synthetic extra display cases and a 500-codepoint snippet boundary.
UPDATE messages SET body=replace(hex(zeroblob(505)),'00','😀') WHERE user_id='a' AND message_id='m1';
UPDATE messages SET body='[image]' WHERE user_id='a' AND message_id='g1';
PRAGMA query_only=ON;
