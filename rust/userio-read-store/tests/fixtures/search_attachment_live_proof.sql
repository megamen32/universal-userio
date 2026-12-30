-- Fixture-only independent extracted-text observation. No file or provider.
CREATE TABLE fixture_live_attachment_text(
 user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,
 extracted_text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
INSERT INTO fixture_live_attachment_text VALUES
 ('fixture-owner','telegram','telegram:a|42:2',0,'ＡＬＰＨＡ beta'),
 ('fixture-owner','telegram','telegram:a|42:2',99,'alpha beta'),
 ('other-owner','telegram','telegram:a|42:1',1,'alpha beta');
-- Current message body deliberately lacks beta and is longer than the
-- existing 300-codepoint display snippet. The attachment proves search
-- eligibility, not a new snippet source.
UPDATE messages SET body='alpha gamma '||replace(hex(zeroblob(360)),'00','x') WHERE rowid=11;
UPDATE search_documents SET text='alpha gamma '||replace(hex(zeroblob(360)),'00','x')||' other author' WHERE id=102;
UPDATE search_fts SET text='alpha gamma '||replace(hex(zeroblob(360)),'00','x')||' other author' WHERE rowid=102;
