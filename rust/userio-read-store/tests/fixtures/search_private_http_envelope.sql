-- Synthetic additions to search_exact_composition.sql, private GET envelope.
ALTER TABLE conversations ADD COLUMN updated_at REAL DEFAULT 0;
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,
  PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,
  PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,
  PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,
  PRIMARY KEY(user_id,key));
CREATE TABLE user_search_settings(user_id TEXT PRIMARY KEY,enabled TEXT,qdrant_url TEXT,
  qdrant_collection TEXT,qdrant_token TEXT,embedding_url TEXT,embedding_model TEXT,
  embedding_token TEXT,dimensions TEXT,priority_conversations TEXT,limits_json TEXT);
INSERT INTO user_preferences VALUES
 ('fixture-owner','capability:read','1',0),
 ('fixture-owner','capability:download','0',0),
 ('fixture-owner','workspace_policy_revision','7',0),
 ('fixture-owner','ai_disabled_account:telegram:b','1',0),
 ('other-owner','capability:read','1',0),
 ('other-owner','capability:download','0',0),
 ('other-owner','workspace_policy_revision','99',0);
INSERT INTO workspace_chat_rules VALUES
 ('fixture-owner','chat','allow','explicit synthetic allow'),
 ('other-owner','chat','ignore','foreign synthetic deny');
