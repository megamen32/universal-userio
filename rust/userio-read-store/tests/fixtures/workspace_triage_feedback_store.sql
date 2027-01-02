CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,
feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,updated_at REAL,PRIMARY KEY(user_id,event_seq));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT);
INSERT INTO workspace_triage VALUES ('owner-a',1,'req','completed',NULL,NULL,NULL,1),('owner-a',2,'req2','review',NULL,NULL,NULL,2),('owner-b',1,'req','completed',NULL,NULL,NULL,3);
INSERT INTO user_preferences VALUES ('owner-a','send_enabled','1',0),('owner-b','send_enabled','0',0);
