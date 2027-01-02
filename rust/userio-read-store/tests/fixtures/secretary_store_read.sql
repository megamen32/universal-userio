CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
 triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,source TEXT NOT NULL,account_ref TEXT NOT NULL,
 peer_id TEXT NOT NULL,message_id TEXT NOT NULL,parent_job_id TEXT,attempt INTEGER NOT NULL DEFAULT 1,
 status TEXT NOT NULL DEFAULT 'accepted',worker_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,
 last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
 PRIMARY KEY(user_id,job_id),UNIQUE(user_id,parent_job_id),UNIQUE(user_id,conversation_id,event_seq,attempt)
);
INSERT INTO conversation_secretary_jobs VALUES
 ('fictional-owner','secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','chat-one',1,'request-one','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-1',NULL,1,'accepted',NULL,'',NULL,'',NULL,20.5,20.75),
 ('fictional-owner','secretary-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb','chat-two',2,'request-two','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-2',NULL,1,'accepted','fixture-worker',NULL,NULL,NULL,NULL,10.5,11.0),
 ('fictional-owner','secretary-cccccccccccccccccccccccccccccccc','chat-one',1,'request-one','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-1','secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',2,'completed','fixture-worker','fixture-session','https://example.invalid/fixture','Итог из вымышленных данных','',30.0,31.0),
 ('fictional-foreign','secretary-dddddddddddddddddddddddddddddddd','foreign-chat',3,'foreign-fixture','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-3',NULL,1,'accepted',NULL,NULL,NULL,NULL,NULL,1.0,2.0),
 ('fictional-foreign','secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','foreign-chat',4,'foreign-fixture','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-4',NULL,1,'running',NULL,NULL,NULL,NULL,NULL,2.0,3.0),
 ('fictional-owner','secretary-eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee','chat-three',3,'request-three','fixture-actor','fixture','fixture-account','fixture-peer','fixture-message-3',NULL,1,'failed',NULL,NULL,NULL,NULL,'fictional error',40.0,41.0);
