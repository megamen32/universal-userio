CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE workspace_triage_settings(user_id TEXT,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL,PRIMARY KEY(user_id));
INSERT INTO user_preferences VALUES('a','capability:send','1',1),('b','capability:send','1',1);
INSERT INTO workspace_triage_settings VALUES('b',0,0.2,0.3,9,1);
