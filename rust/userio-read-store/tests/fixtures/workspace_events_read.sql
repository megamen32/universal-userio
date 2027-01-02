CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY, user_id TEXT, source TEXT,
 message_id TEXT, conversation_id TEXT, eligible INTEGER, reconciled INTEGER);
CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,
 sender TEXT,body TEXT,received_at REAL,direction TEXT,sender_is_bot INTEGER,
 seen_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversations(user_id TEXT,id TEXT,route_id TEXT,account_ref TEXT,
 peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,
 PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,
 PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,
 PRIMARY KEY(user_id,conversation_id));
INSERT INTO conversations VALUES
 ('owner-a','direct','route','account','peer','direct'),
 ('owner-a','group','route','account','peer','group'),
 ('owner-a','allow','route','account','peer','channel'),
 ('owner-a','deny','route','account','peer','direct'),
 ('owner-a','exclude','route','account','peer','direct'),
 ('owner-b','direct','other-route','other-account','other-peer','direct');
INSERT INTO workspace_chat_rules VALUES
 ('owner-a','allow','allow'),('owner-a','deny','ignore'),('owner-a','exclude','allow'),
 ('owner-b','direct','allow');
INSERT INTO workspace_policy_defaults VALUES ('owner-a','group',1);
INSERT INTO workspace_exclusions VALUES ('owner-a','exclude');
INSERT INTO workspace_events VALUES
 (1,'owner-a','fixture','m1','direct',1,0),
 (2,'owner-b','fixture','m1','direct',1,0),
 (3,'owner-a','fixture','m3','group',1,0),
 (4,'owner-a','fixture','m4','allow',1,0),
 (5,'owner-a','fixture','m5','deny',1,0),
 (6,'owner-a','fixture','m6','exclude',1,0),
 (7,'owner-a','fixture','m7','direct',0,0),
 (8,'owner-a','fixture','m8','direct',1,0),
 (9,'owner-a','fixture','missing','direct',1,0),
 (10,'owner-b','fixture','m10','direct',0,0);
INSERT INTO messages
 SELECT user_id,source,message_id,conversation_id,'fictional sender','fictional body',
        seq+0.25,CASE WHEN seq=8 THEN 'outgoing' ELSE 'incoming' END,seq%2,NULL
 FROM workspace_events WHERE message_id<>'missing';
