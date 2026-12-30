CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,status TEXT,outbox_receipt TEXT,delivery_attempt_generation INTEGER,delivery_evidence_json TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE draft_delivery_reconciliation_events(event_id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,draft_id TEXT NOT NULL,
 checked_at REAL NOT NULL,automatic INTEGER NOT NULL,previous_status TEXT NOT NULL,previous_delivery_state TEXT NOT NULL,new_status TEXT NOT NULL,
 new_delivery_state TEXT NOT NULL,resolution TEXT NOT NULL,reason TEXT NOT NULL,evidence_json TEXT NOT NULL);
INSERT INTO conversations VALUES ('fictional-owner','chat','telegram','account','peer');
INSERT INTO phone_conversation_aliases VALUES ('fictional-owner','alias','chat');
INSERT INTO drafts VALUES ('fictional-owner','draft','chat','delivery_unknown',NULL,2,'{"history":{"status":"unknown"}}');
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<22)
INSERT INTO draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json)
SELECT 'fictional-owner','draft',100-i,i%2,'sending','claimed','delivery_unknown','unknown','unknown','fixture-'||i,
 CASE WHEN i=22 THEN '' WHEN i=21 THEN 'null' ELSE '{"fictional":true}' END FROM n;
INSERT INTO draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json)
 VALUES ('foreign','draft',999,0,'approved','delivered','approved','delivered','accepted','foreign','{}'),
 ('fictional-owner','other',999,0,'approved','delivered','approved','delivered','accepted','other','{}');
