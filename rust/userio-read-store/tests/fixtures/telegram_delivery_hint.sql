CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,
 delivery_attempt_generation INTEGER,PRIMARY KEY(user_id,id));
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,
 PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,
 received_at REAL,deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
INSERT INTO conversations VALUES
 ('owner-a','chat','telegram','fixture-account','fixture-peer'),
 ('owner-a','other-chat','telegram','fixture-account','other-peer'),
 ('owner-b','chat','telegram','fixture-account','fixture-peer');
INSERT INTO drafts VALUES
 ('owner-a','draft','chat','fictional text','sending',4),
 ('owner-a','identical','chat','fictional text','sending',2),
 ('owner-a','competitor','chat','different fictional','delivery_unknown',1),
 ('owner-a','other-draft','other-chat','different fictional','approved',1),
 ('owner-b','draft','chat','foreign fictional','sending',9);
INSERT INTO messages VALUES
 ('owner-a','chat','telegram','fixture-account|fixture-peer:10',10,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:11',11,1),
 ('owner-a','chat','telegram','bad-prefix:12',12,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:00013',13,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:2147483646',14,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:2147483647',15,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:0',16,NULL),
 ('owner-a','chat','telegram','fixture-account|fixture-peer:١٧',17,NULL),
 ('owner-a','other-chat','telegram','fixture-account|other-peer:99',11,NULL),
 ('owner-a','chat','matrix','foreign-source:1',11,NULL),
 ('owner-b','chat','telegram','fixture-account|fixture-peer:80',11,NULL);
