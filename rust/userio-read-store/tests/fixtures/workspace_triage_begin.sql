CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
CREATE TABLE workspace_events(user_id TEXT,seq INTEGER,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,PRIMARY KEY(user_id,seq));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,sender TEXT,body TEXT,received_at REAL,direction TEXT,sender_is_bot INTEGER,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversations(user_id TEXT,id TEXT,route_id TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,outbox_receipt TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE workspace_triage(user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,request_id TEXT NOT NULL,status TEXT NOT NULL,
result_json TEXT,draft_ids_json TEXT NOT NULL DEFAULT '[]',attempts INTEGER NOT NULL DEFAULT 0,last_error TEXT,
send_state TEXT NOT NULL DEFAULT 'none',selected_draft_id TEXT,send_actor TEXT,send_receipt TEXT,
deep_actor TEXT,deep_requested_at REAL,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,
created_at REAL NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,event_seq),UNIQUE(user_id,request_id));
INSERT INTO conversations VALUES('a','c','route','acct','peer','direct'),('b','c','route','acct','peer','direct');
INSERT INTO messages VALUES('a','telegram','m','sender','fictional',1,'incoming',0),
('b','telegram','m','sender','other fictional',1,'incoming',0);
INSERT INTO workspace_events VALUES('a',1,'telegram','m','c',1,0),('a',2,'telegram','m','c',1,0),
('b',1,'telegram','m','c',1,0);
INSERT INTO drafts VALUES('a','d','c','fixture answer','proposed',NULL),('b','d','c','foreign answer','sent','other');
