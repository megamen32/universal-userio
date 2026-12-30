-- Minimal relevant legacy schema for a disposable synthetic policy snapshot.
-- Nullable rule/exclusion reason intentionally exercises legacy COALESCE.
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,
  peer_id TEXT,sender TEXT,conversation_kind TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,
  PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,
  PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,
  PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,
  PRIMARY KEY(user_id,key));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
  PRIMARY KEY(user_id,old_id));
