-- Fictional owner and foreign-owner exclusion metadata only.
CREATE TABLE conversations(user_id TEXT,id TEXT,sender TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
INSERT INTO conversations VALUES
 ('fixture-owner','c1','Toy chat one'),('fixture-owner','c2','Toy chat two'),
 ('foreign-owner','c1','Foreign chat'),('foreign-owner','orphan','Foreign orphan');
INSERT INTO workspace_exclusions VALUES
 ('fixture-owner','c2','telegram','toy reason',1.25,8.0),
 ('fixture-owner','c1','sms','',1.5,8.0),
 ('fixture-owner','orphan','sms','toy orphan',2.5,9.0),
 ('foreign-owner','c1','telegram','foreign rule',1,999);
