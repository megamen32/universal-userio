-- Fictional display-only claim metadata; hidden placeholder never selected.
CREATE TABLE workspace_claims(user_id TEXT,event_seq INTEGER,worker_id TEXT,lease_token_hash TEXT,
 status TEXT,lease_expires_at REAL,attempts INTEGER,claimed_at REAL,updated_at REAL,completed_at REAL,last_error TEXT,
 PRIMARY KEY(user_id,event_seq));
CREATE TABLE workspace_claim_log(id INTEGER PRIMARY KEY,user_id TEXT,event_seq INTEGER,worker_id TEXT,action TEXT,at REAL,detail TEXT);
INSERT INTO workspace_claims VALUES
 ('fixture-owner',7,'toy-worker','never-output','claimed',50.5,2,1.25,9.5,NULL,NULL),
 ('foreign-owner',7,'foreign-worker','never-output','completed',99,1,1,9,10,'foreign error'),
 ('fixture-owner',8,'toy-other','never-output','failed',50,1,1,2,3,'toy error');
INSERT INTO workspace_claim_log VALUES
 (5,'fixture-owner',7,'toy-worker','renew',9.5,NULL),
 (1,'fixture-owner',7,'toy-worker','claim',1.25,'toy detail'),
 (3,'foreign-owner',7,'foreign-worker','complete',10,'foreign detail'),
 (2,'fixture-owner',8,'toy-other','fail',3,'toy error'),
 (9,'fixture-owner',999,'toy-orphan','fail',4,'orphan log');
