CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    PRIMARY KEY(user_id,source,message_id));
INSERT INTO messages VALUES
 ('fictional-owner-a','local','same-key','first'),
 ('fictional-owner-a','other','same-key','second'),
 ('fictional-owner-a','local','empty-conversation',''),
 ('fictional-owner-b','local','foreign-only','third');
