CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id));
INSERT INTO messages VALUES
 ('fictional-a','local','same','local-chat',10,NULL),
 ('fictional-a','other','same','other-chat',20,NULL),
 ('fictional-a','email','mail-key','email-chat',10,NULL),
 ('fictional-a','gmail:fictional','mail-key','gmail-chat',20,NULL),
 ('fictional-a','email:fictional','mail-key','imap-chat',30,NULL),
 ('fictional-a','mail','unique-mail','deleted-chat',100,101),
 ('fictional-a','gmail:fictional','unique-mail','gmail-chat',20,NULL),
 ('fictional-b','local','same','foreign-chat',900,NULL),
 ('fictional-b','local','foreign-only','foreign-chat',901,NULL);
