-- Synthetic extension to existing exact composition fixture. No attachment
-- files, downloads, provider data or live extracted text evidence.
CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
CREATE TRIGGER combined_attachment_insert AFTER INSERT ON attachment_search_text BEGIN
 INSERT INTO attachment_search_fts(rowid,text) VALUES(new.rowid,new.text); END;
CREATE TRIGGER combined_attachment_delete AFTER DELETE ON attachment_search_text BEGIN
 INSERT INTO attachment_search_fts(attachment_search_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;
CREATE TRIGGER combined_attachment_remove AFTER DELETE ON message_attachments BEGIN
 DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename)
 VALUES ('fixture-owner','telegram','telegram:a|42:1',2,'document','','fixture'),
        ('fixture-owner','telegram','telegram:a|42:2',0,'document','','fixture'),
        ('other-owner','telegram','telegram:a|42:1',1,'document','','foreign-fixture');
INSERT INTO attachment_search_text VALUES
 ('fixture-owner','telegram','telegram:a|42:1',2,'alpha beta'),
 ('fixture-owner','telegram','telegram:a|42:2',0,'alpha beta'),
 ('fixture-owner','telegram','telegram:a|42:stale',99,'alpha beta'),
 ('other-owner','telegram','telegram:a|42:1',1,'alpha beta');
UPDATE search_documents SET text='alpha beta stale former author' WHERE id=105;
UPDATE search_fts SET text='alpha beta stale former author' WHERE rowid=105;
