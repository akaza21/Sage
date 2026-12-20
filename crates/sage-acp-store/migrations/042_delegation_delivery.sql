-- Widens `delegated_subthreads` to the 9-state sage-agents/2 lifecycle with
-- generation counters, read receipts, wake offers, and effort/progress columns,
-- and adds bounded `delegation_requests`, `delegation_wakes`, and
-- `delegation_root_counters` tables.

CREATE TABLE delegated_subthreads_v42 (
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
  requested_effort TEXT
    CHECK (requested_effort IS NULL OR length(CAST(requested_effort AS BLOB)) BETWEEN 1 AND 32),
  access_mode TEXT NOT NULL DEFAULT 'readOnly'
    CHECK (access_mode IN ('readOnly', 'ask', 'plan', 'acceptEdits', 'workspaceWrite', 'auto', 'fullAccess')),
  workspace_mode TEXT NOT NULL DEFAULT 'readOnly'
    CHECK (workspace_mode IN ('readOnly', 'shared', 'worktree')),
  lifecycle TEXT NOT NULL DEFAULT 'queued'
    CHECK (lifecycle IN ('queued', 'starting', 'running', 'waiting', 'completed', 'failed', 'cancelled', 'timedOut', 'orphaned')),
  state_reason TEXT
    CHECK (state_reason IS NULL OR length(CAST(state_reason AS BLOB)) BETWEEN 1 AND 64),
  wait_reason TEXT
    CHECK (wait_reason IS NULL OR wait_reason IN ('approval', 'input', 'spawnApproval')),
  wake_mode TEXT NOT NULL DEFAULT 'always'
    CHECK (wake_mode IN ('always', 'never')),
  settle_generation INTEGER NOT NULL DEFAULT 0 CHECK (settle_generation >= 0),
  notified_generation INTEGER NOT NULL DEFAULT 0 CHECK (notified_generation BETWEEN 0 AND settle_generation),
  acked_generation INTEGER NOT NULL DEFAULT 0 CHECK (acked_generation BETWEEN 0 AND settle_generation),
  offered_wake_id TEXT
    CHECK (offered_wake_id IS NULL OR length(CAST(offered_wake_id AS BLOB)) BETWEEN 1 AND 128),
  initial_prompt TEXT
    CHECK (initial_prompt IS NULL OR length(CAST(initial_prompt AS BLOB)) <= 16384),
  last_progress_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  FOREIGN KEY (project_id, child_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  FOREIGN KEY (project_id, parent_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  FOREIGN KEY (project_id, root_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  CHECK (child_chat_id <> parent_chat_id)
) STRICT;

INSERT INTO delegated_subthreads_v42 (
  child_chat_id, project_id, parent_chat_id, root_chat_id, parent_turn_id,
  depth, role, requested_binding_id, requested_model_id, requested_effort,
  access_mode, workspace_mode, lifecycle, state_reason, wait_reason,
  wake_mode, settle_generation, notified_generation, acked_generation,
  offered_wake_id, initial_prompt, last_progress_at, created_at, updated_at
)
SELECT
  child_chat_id, project_id, parent_chat_id, root_chat_id, parent_turn_id,
  depth, role, requested_binding_id, requested_model_id, NULL,
  access_mode, workspace_mode,
  CASE lifecycle WHEN 'active' THEN 'running' ELSE lifecycle END,
  NULL, NULL,
  'always', 0, 0, 0,
  NULL, NULL, updated_at, created_at, updated_at
FROM delegated_subthreads;

DROP TABLE delegated_subthreads;
ALTER TABLE delegated_subthreads_v42 RENAME TO delegated_subthreads;

CREATE INDEX idx_delegated_subthreads_parent
  ON delegated_subthreads(project_id, parent_chat_id, created_at ASC);

CREATE INDEX idx_delegated_subthreads_root
  ON delegated_subthreads(project_id, root_chat_id, created_at ASC);

CREATE TABLE delegation_requests (
  project_id TEXT NOT NULL
    CHECK (length(CAST(project_id AS BLOB)) BETWEEN 1 AND 512),
  parent_chat_id TEXT NOT NULL
    CHECK (length(CAST(parent_chat_id AS BLOB)) BETWEEN 1 AND 512),
  tool TEXT NOT NULL CHECK (tool IN ('spawn', 'send', 'cancel')),
  client_request_id TEXT NOT NULL
    CHECK (length(CAST(client_request_id AS BLOB)) BETWEEN 1 AND 128),
  args_sha256 BLOB NOT NULL CHECK (length(args_sha256) = 32),
  result_json TEXT NOT NULL CHECK (length(CAST(result_json AS BLOB)) <= 16384),
  created_at INTEGER NOT NULL,
  PRIMARY KEY (project_id, parent_chat_id, tool, client_request_id),
  FOREIGN KEY (project_id, parent_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE
) STRICT;

CREATE TABLE delegation_wakes (
  wake_id TEXT PRIMARY KEY
    CHECK (length(CAST(wake_id AS BLOB)) BETWEEN 1 AND 128),
  project_id TEXT NOT NULL
    CHECK (length(CAST(project_id AS BLOB)) BETWEEN 1 AND 512),
  parent_chat_id TEXT NOT NULL
    CHECK (length(CAST(parent_chat_id AS BLOB)) BETWEEN 1 AND 512),
  root_chat_id TEXT NOT NULL
    CHECK (length(CAST(root_chat_id AS BLOB)) BETWEEN 1 AND 512),
  wake_number INTEGER NOT NULL DEFAULT 1 CHECK (wake_number >= 1),
  child_generations_json TEXT NOT NULL
    CHECK (length(CAST(child_generations_json AS BLOB)) <= 4096),
  mode TEXT NOT NULL CHECK (mode IN ('startedTurn', 'steered', 'deferred', 'capped')),
  state TEXT NOT NULL CHECK (state IN ('offered', 'accepted', 'lost')),
  reoffer_of TEXT
    CHECK (reoffer_of IS NULL OR length(CAST(reoffer_of AS BLOB)) BETWEEN 1 AND 128),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  FOREIGN KEY (project_id, parent_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE,
  FOREIGN KEY (project_id, root_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_delegation_wakes_root
  ON delegation_wakes(project_id, root_chat_id, created_at ASC);

CREATE INDEX idx_delegation_wakes_capped_offered
  ON delegation_wakes(project_id, parent_chat_id)
  WHERE mode = 'capped' AND state = 'offered';

CREATE TABLE delegation_root_counters (
  project_id TEXT NOT NULL
    CHECK (length(CAST(project_id AS BLOB)) BETWEEN 1 AND 512),
  root_chat_id TEXT NOT NULL
    CHECK (length(CAST(root_chat_id AS BLOB)) BETWEEN 1 AND 512),
  wake_count INTEGER NOT NULL DEFAULT 0 CHECK (wake_count >= 0),
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (project_id, root_chat_id),
  FOREIGN KEY (project_id, root_chat_id) REFERENCES chats(project_id, id) ON DELETE CASCADE
) STRICT;
