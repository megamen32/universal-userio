ALTER TABLE messages ADD COLUMN sender TEXT NOT NULL DEFAULT 'fixture';
ALTER TABLE messages ADD COLUMN seen_at REAL;
ALTER TABLE messages ADD COLUMN edited_at REAL;
ALTER TABLE messages ADD COLUMN provider_read INTEGER;
ALTER TABLE messages ADD COLUMN provider_thread_id TEXT NOT NULL DEFAULT '';
UPDATE messages SET provider_read=0 WHERE user_id='fixture-owner' AND message_id='fixture-in';
CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,size INTEGER,
 src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,
 provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,provider_media_id)
 VALUES ('fixture-owner','max','fixture-in',4,'file','application/pdf','fictional.pdf',123,'fixture-media'),
 ('fixture-owner','max','fixture-in',1,'image','image/png','picture.png',0,NULL),
 ('foreign-owner','max','fixture-in',2,'file','application/pdf','foreign.pdf',100,NULL);
