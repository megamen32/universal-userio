CREATE TABLE IF NOT EXISTS profile_shares
    (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, grantee_id TEXT NOT NULL,
     account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL, peers TEXT NOT NULL,
     created_at REAL NOT NULL, revoked_at REAL);
CREATE TABLE IF NOT EXISTS profile_share_audit
    (id INTEGER PRIMARY KEY AUTOINCREMENT, share_id TEXT NOT NULL,
     actor_id TEXT NOT NULL, operation TEXT NOT NULL, outcome TEXT NOT NULL,
     action_id TEXT, at REAL NOT NULL);
INSERT INTO profile_shares VALUES
 ('outgoing-revoked','fictional-other-owner','third','telegram:fixture',2,'never-return-peers',1,5),
 ('incoming','third','fictional-other-owner','telegram:fixture',2,'never-return-incoming',1,NULL),
 ('foreign','fictional-configured-owner','third','telegram:fixture',2,'never-return-foreign',1,NULL),
 ('case-mismatch','FICTIONAL-OTHER-OWNER','third','telegram:fixture',2,'never-return-case',1,NULL),
 ('own-empty','fictional-other-owner','third','telegram:fixture',2,'never-return-empty',1,NULL);
WITH RECURSIVE numbers(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM numbers WHERE i<205)
 INSERT INTO profile_share_audit(share_id,actor_id,operation,outcome,action_id,at)
 SELECT 'outgoing-revoked','third','fixture-op','ok',
 CASE WHEN i=205 THEN NULL ELSE 'action-'||i END,CAST(i AS REAL) FROM numbers;
INSERT INTO profile_share_audit(share_id,actor_id,operation,outcome,action_id,at) VALUES
 ('incoming','third','never-return-incoming','ok',NULL,999),
 ('foreign','third','never-return-foreign','ok',NULL,999),
 ('case-mismatch','third','never-return-case','ok',NULL,999);
