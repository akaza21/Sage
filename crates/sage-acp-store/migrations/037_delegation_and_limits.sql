-- Rebuilds durable ACP usage tables with widened CHECK ceilings matching
-- `LIMITS.durable` and adds the `delegated_subthreads` table for durable
-- cross-harness agent delegation.

CREATE TABLE acp_project_usage_v37 (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE RESTRICT,
  chat_count INTEGER NOT NULL CHECK (chat_count BETWEEN 0 AND 512),
  session_count INTEGER NOT NULL CHECK (session_count BETWEEN 0 AND 2048),
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 32768),
  item_count INTEGER NOT NULL CHECK (item_count >= 0),
  fact_count INTEGER NOT NULL CHECK (fact_count >= 0),
  payload_bytes INTEGER NOT NULL CHECK (payload_bytes >= 0),
  revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO acp_project_usage_v37
  (project_id, chat_count, session_count, turn_count, item_count, fact_count, payload_bytes, revision)
SELECT project_id, chat_count, session_count, turn_count, item_count, fact_count, payload_bytes, revision
FROM acp_project_usage;

DROP TABLE acp_project_usage;
ALTER TABLE acp_project_usage_v37 RENAME TO acp_project_usage;

CREATE TABLE acp_session_usage_v37 (
  project_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  session_id TEXT PRIMARY KEY,
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 5000),
  item_count INTEGER NOT NULL CHECK (item_count BETWEEN 0 AND 25000),
  item_bytes INTEGER NOT NULL CHECK (item_bytes BETWEEN 0 AND 67108864),
  fact_count INTEGER NOT NULL CHECK (fact_count BETWEEN 0 AND 200000),
  fact_bytes INTEGER NOT NULL CHECK (fact_bytes BETWEEN 0 AND 268435456),
  payload_bytes INTEGER NOT NULL CHECK (payload_bytes BETWEEN 0 AND 1073741824),
  revision INTEGER NOT NULL CHECK (revision >= 0),
  FOREIGN KEY (project_id, chat_id, session_id)
    REFERENCES agent_sessions(project_id, chat_id, id) ON DELETE RESTRICT
) STRICT;

INSERT INTO acp_session_usage_v37
  (project_id, chat_id, session_id, turn_count, item_count, item_bytes, fact_count, fact_bytes, payload_bytes, revision)
SELECT project_id, chat_id, session_id, turn_count, item_count, item_bytes, fact_count, fact_bytes, payload_bytes, revision
FROM acp_session_usage;

DROP TABLE acp_session_usage;
ALTER TABLE acp_session_usage_v37 RENAME TO acp_session_usage;

CREATE TABLE acp_store_usage_v37 (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  chat_count INTEGER NOT NULL CHECK (chat_count BETWEEN 0 AND 4096),
  session_count INTEGER NOT NULL CHECK (session_count BETWEEN 0 AND 16384),
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 131072),
  item_count INTEGER NOT NULL CHECK (item_count BETWEEN 0 AND 250000),
  item_bytes INTEGER NOT NULL CHECK (item_bytes BETWEEN 0 AND 268435456),
  fact_count INTEGER NOT NULL CHECK (fact_count BETWEEN 0 AND 2000000),
  fact_bytes INTEGER NOT NULL CHECK (fact_bytes BETWEEN 0 AND 268435456),
  shared_payload_bytes INTEGER NOT NULL CHECK (shared_payload_bytes BETWEEN 0 AND 1073741824),
  revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO acp_store_usage_v37
  (singleton, chat_count, session_count, turn_count, item_count, item_bytes, fact_count, fact_bytes, shared_payload_bytes, revision)
SELECT singleton, chat_count, session_count, turn_count, item_count, item_bytes, fact_count, fact_bytes, shared_payload_bytes, revision
FROM acp_store_usage;

DROP TABLE acp_store_usage;
ALTER TABLE acp_store_usage_v37 RENAME TO acp_store_usage;

CREATE TABLE delegated_subthreads (
  child_chat_id TEXT PRIMARY KEY
    CHECK (length(CAST(child_chat_id AS BLOB)) BETWEEN 1 AND 512),
  project_id TEXT NOT NULL
    CHECK (length(CAST(project_id AS BLOB)) BETWEEN 1 AND 512),
  parent_chat_id TEXT NOT NULL
    CHECK (length(CAST(parent_chat_id AS BLOB)) BETWEEN 1 AND 512),
  root_chat_id TEXT NOT NULL
    CHECK (length(CAST(root_chat_id AS BLOB)) BETWEEN 1 AND 512),
  parent_turn_id TEXT
    CHECK (parent_turn_id IS NULL OR length(CAST(parent_turn_id AS BLOB)) BETWEEN 1 AND 512),
  depth INTEGER NOT NULL CHECK (depth BETWEEN 1 AND 2),
  role TEXT NOT NULL DEFAULT ''
    CHECK (length(CAST(role AS BLOB)) <= 128),
  requested_binding_id TEXT
    CHECK (requested_binding_id IS NULL OR length(CAST(requested_binding_id AS BLOB)) BETWEEN 1 AND 256),
  requested_model_id TEXT
    CHECK (requested_model_id IS NULL OR length(CAST(requested_model_id AS BLOB)) BETWEEN 1 AND 256),
  access_mode TEXT NOT NULL DEFAULT 'readOnly'
    CHECK (access_mode IN ('readOnly', 'ask', 'plan', 'acceptEdits', 'workspaceWrite', 'auto', 'fullAccess')),
  workspace_mode TEXT NOT NULL DEFAULT 'readOnly'
    CHECK (workspace_mode IN ('readOnly', 'shared', 'worktree')),
  lifecycle TEXT NOT NULL DEFAULT 'active'
    CHECK (lifecycle IN ('active', 'completed', 'failed', 'cancelled')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  FOREIGN KEY (project_id, child_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  FOREIGN KEY (project_id, parent_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  FOREIGN KEY (project_id, root_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  CHECK (child_chat_id <> parent_chat_id)
) STRICT;

CREATE INDEX idx_delegated_subthreads_parent
  ON delegated_subthreads(project_id, parent_chat_id, created_at ASC);

CREATE INDEX idx_delegated_subthreads_root
  ON delegated_subthreads(project_id, root_chat_id, created_at ASC);
