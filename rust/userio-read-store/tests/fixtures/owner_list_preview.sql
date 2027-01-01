-- Synthetic preview-only data. No credential, provider, or deployed storage.
CREATE TABLE messages(user_id TEXT,conversation_id TEXT,body TEXT NOT NULL,received_at REAL,deleted_at REAL);
INSERT INTO messages VALUES
 ('fixture-owner','replace','[image]',50,NULL),
 ('fixture-owner','replace','deleted text',49,50),
 ('fixture-owner','replace','actual fixture text 😀',48,NULL),
 ('foreign-owner','replace','foreign text',999,NULL),
 ('fixture-owner','empty','[image]',50,NULL),
 ('fixture-owner','empty','',49,NULL),
 ('fixture-owner','empty','older text',48,NULL),
 ('fixture-owner','cutoff','too old',1,NULL),
 ('fixture-owner','boundary','boundary text',1,NULL),
 ('fixture-owner','whitespace',' [image] ',50,NULL),
 ('fixture-owner','ordinary','not queried',50,NULL);
WITH RECURSIVE seq(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM seq WHERE n<31)
INSERT INTO messages SELECT 'fixture-owner','cutoff','[file]',n,NULL FROM seq;
WITH RECURSIVE seq(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM seq WHERE n<30)
INSERT INTO messages SELECT 'fixture-owner','boundary','[file]',n,NULL FROM seq;
