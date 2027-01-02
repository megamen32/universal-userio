CREATE TABLE message_attachments (
 user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
 filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
 PRIMARY KEY(user_id,source,message_id,idx)
);
INSERT INTO message_attachments VALUES
 ('fictional-owner-a','fictional-channel','fictional-message',0,'document','application/octet-stream','fictional-one.bin',NULL,NULL,NULL,NULL),
 ('fictional-owner-b','fictional-channel','fictional-message',0,'document','application/octet-stream','fictional-two.bin',NULL,NULL,NULL,NULL);
