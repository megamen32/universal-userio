CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,route_id TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,outbox_receipt TEXT,
 approved_at REAL,sending_at REAL,schedule_date TEXT,delivery_state TEXT,delivery_attempt_generation INTEGER,media_ids TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE vk_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
CREATE TABLE max_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
INSERT INTO conversations VALUES ('fictional-owner','fixture-chat','telegram','fixture-route','fixture-account','fixture-peer');
INSERT INTO drafts VALUES ('fictional-owner','fixture-draft','fixture-chat','reviewed','approved','fixture-receipt',123,NULL,NULL,'delivered',3,'[]'),
 ('foreign-owner','fixture-draft','fixture-chat','foreign','approved','foreign-receipt',123,NULL,NULL,'delivered',3,'[]');
INSERT INTO conversations VALUES ('fictional-owner','fixture-gmail-chat','gmail:fixture-account','fixture-route','fixture-account','fixture-peer');
INSERT INTO drafts VALUES ('fictional-owner','fixture-gmail-draft','fixture-gmail-chat','reviewed','approved','himalaya:fixture-account:fixture-gmail-draft:fixture-message:saved',123,NULL,NULL,'delivered',3,'[]');
