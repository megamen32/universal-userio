CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
 idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,size INTEGER,
 src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,
 provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE provider_accounts(user_id TEXT NOT NULL,id TEXT NOT NULL,display_name TEXT NOT NULL,PRIMARY KEY(user_id,id));
