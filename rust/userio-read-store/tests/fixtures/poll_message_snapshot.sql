CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,
 received_at REAL,seen_at REAL,edited_at REAL,provider_read INTEGER,provider_reply_to TEXT NOT NULL DEFAULT '',provider_thread_id TEXT NOT NULL DEFAULT '',deleted_at REAL,
 PRIMARY KEY(user_id,source,message_id));
INSERT INTO conversations VALUES ('synthetic-owner','synthetic-room','telegram','telegram:123','synthetic-group');
INSERT INTO messages VALUES ('synthetic-owner','telegram','legacy:77','synthetic-room','fixture','body','incoming',1700000077,NULL,NULL,0,'','',NULL);
