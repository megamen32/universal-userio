CREATE TABLE messages (
 user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
 received_at REAL NOT NULL,seen_at REAL,PRIMARY KEY(user_id,source,message_id)
);
INSERT INTO messages VALUES ('fictional-owner-a','fictional-channel','fictional-message','fictional-chat','fictional sender','fictional body',10.5,NULL);
INSERT INTO messages VALUES ('fictional-owner-b','fictional-channel','fictional-message','fictional-chat','other fictional sender','other fictional body',11.5,12.5);
