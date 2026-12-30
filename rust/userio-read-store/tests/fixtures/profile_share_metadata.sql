-- Fictional display metadata only. Peer lists are deliberately not populated
-- with identifiers and are never selected by the Rust projection.
INSERT INTO profile_shares(id,owner_id,grantee_id,account_ref,folder_id,peers,created_at,revoked_at) VALUES
 ('fixture-new','fixture-owner-z','fixture-a','telegram:fixture-z',7,'[]',20,NULL),
 ('fixture-old','fixture-owner-y','fixture-a','telegram:fixture-y',2,'[]',10,NULL),
 ('fixture-revoked','fixture-owner-y','fixture-a','telegram:fixture-y',4,'[]',5,0),
 ('fixture-outgoing','fixture-a','fixture-b','telegram:fixture-a',6,'[]',8,NULL),
 ('fixture-outgoing-revoked','fixture-a','fixture-b','telegram:fixture-a',9,'[]',3,50),
 ('fixture-foreign','fixture-owner-y','fixture-c','telegram:fixture-y',3,'[]',1,NULL),
 ('fixture-second-b','fixture-owner-z','fixture-b','telegram:fixture-z',5,'[]',12,NULL);
