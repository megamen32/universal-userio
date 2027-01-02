CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,direction TEXT NOT NULL,seen_at REAL,deleted_at REAL,provider_read INTEGER,PRIMARY KEY(user_id,source,message_id));
INSERT INTO messages VALUES
 ('owner-a','telegram','ordinary','chat-a','incoming',NULL,NULL,0),
 ('owner-a','telegram','outgoing','chat-a','outgoing',NULL,NULL,0),
 ('owner-a','telegram','deleted','chat-a','incoming',NULL,12,0),
 ('owner-a','telegram','already','chat-a','incoming',5,NULL,1),
 ('owner-a','local','ordinary','chat-b','incoming',NULL,NULL,0),
 ('owner-b','telegram','ordinary','chat-b','incoming',NULL,NULL,0),
 ('owner-b','telegram','foreign-only','chat-b','incoming',NULL,NULL,0);
