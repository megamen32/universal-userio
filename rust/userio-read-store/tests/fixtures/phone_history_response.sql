CREATE TABLE phone_conversation_aliases (user_id TEXT NOT NULL,old_id TEXT NOT NULL,
    canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));
CREATE TABLE conversations (user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,
    PRIMARY KEY(user_id,id));
CREATE TABLE messages (user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,direction TEXT NOT NULL,
    received_at REAL NOT NULL,seen_at REAL,edited_at REAL,provider_read INTEGER,deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id));
CREATE TABLE message_attachments (user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,
    size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,
    transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
    PRIMARY KEY(user_id,source,message_id,idx));
INSERT INTO conversations VALUES ('fixture-a','canonical','phone'),('fixture-a','not-phone','sms'),
    ('fixture-b','canonical','phone');
INSERT INTO phone_conversation_aliases VALUES ('fixture-a','old','canonical'),('fixture-b','foreign-alias','canonical');
INSERT INTO messages VALUES
    ('fixture-a','phone','m0','canonical','fixture','старое','incoming',1.0,NULL,NULL,NULL,NULL),
    ('fixture-a','phone','m1','canonical','fixture','строка 😀','incoming',2.0,NULL,NULL,0,NULL),
    ('fixture-a','phone','m2','canonical','fixture','запись','outgoing',3.0,3.25,3.5,1,NULL),
    ('fixture-a','phone','m3','canonical','fixture','anchor','incoming',4.0,NULL,NULL,NULL,NULL),
    ('fixture-a','phone','deleted','canonical','fixture','deleted','incoming',3.5,NULL,NULL,NULL,3.75),
    ('fixture-b','phone','m2','canonical','foreign','foreign','incoming',3.0,NULL,NULL,NULL,NULL);
INSERT INTO message_attachments VALUES
    ('fixture-a','phone','m2',1,'audio','audio/wav','fixture.wav',32,NULL,'fixture-audio',NULL,'пример',NULL,NULL,'fixture-media'),
    ('fixture-a','phone','m2',0,'file','text/plain','fixture.txt',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
    ('fixture-b','phone','m2',0,'audio','audio/wav','foreign.wav',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL);
PRAGMA query_only=ON;
