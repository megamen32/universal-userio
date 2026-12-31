CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,result_json TEXT,draft_ids_json TEXT,attempts INTEGER,last_error TEXT,send_state TEXT,selected_draft_id TEXT,send_receipt TEXT,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,updated_at REAL,PRIMARY KEY(user_id,event_seq));
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,created_at REAL,outbox_receipt TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT);
CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT);
CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER);
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
INSERT INTO user_preferences VALUES ('owner-a','capability:send','1',0),('owner-a','workspace_policy_revision','4',0),('owner-b','workspace_policy_revision','8',0);
INSERT INTO workspace_triage VALUES
 ('owner-a',1,'req','completed','{}','["old","fresh"]',1,NULL,'none','old',NULL,NULL,NULL,NULL,1),
 ('owner-b',4,'req','completed','{}','["old"]',1,NULL,'none','old',NULL,NULL,NULL,NULL,3);
INSERT INTO drafts VALUES ('owner-a','old','chat','fictional','proposed',1,NULL),
 ('owner-a','fresh','chat','fictional','proposed',3000000,NULL),
 ('owner-b','old','chat','fictional','proposed',1,NULL);
INSERT INTO draft_context_snapshots VALUES ('owner-a','old'),('owner-b','old');
INSERT INTO draft_reply_origins VALUES ('owner-a','old'),('owner-b','old');
INSERT INTO conversations VALUES ('owner-a','chat','mail','account-a'),('owner-a','other','mail','account-a'),('owner-b','chat','mail','account-b');
INSERT INTO messages VALUES ('owner-a','mail','m1','chat'),('owner-a','mail','m2','chat'),('owner-a','mail','m3','other'),('owner-b','mail','m1','chat');
INSERT INTO workspace_events VALUES (1,'owner-a','mail','m1','chat',1),(2,'owner-a','mail','m2','chat',1),(3,'owner-a','mail','m3','other',1),(4,'owner-b','mail','m1','chat',1);
INSERT INTO workspace_chat_rules VALUES ('owner-a','chat','allow','old-rule',10,11),('owner-b','chat','allow','other-owner',20,21);
INSERT INTO workspace_exclusions VALUES ('owner-a','chat','mail','old-exclusion',12,13);
