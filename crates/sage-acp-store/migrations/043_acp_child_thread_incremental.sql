-- Normalizes streaming subagent child transcripts into per-turn and per-item
-- tables while keeping a minimal ~90-byte stub header in
-- `acp_child_thread_transcripts` to satisfy migration 016 CHECK constraints
-- and avoid 1-4 MiB row rewrites on live delta `updated_at` bumps (#1423).

CREATE TABLE acp_child_thread_meta (
  native_child_thread_id TEXT PRIMARY KEY
    REFERENCES acp_child_thread_transcripts(native_child_thread_id) ON DELETE CASCADE,
  retention_limited INTEGER NOT NULL CHECK (retention_limited IN (0, 1)),
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 128),
  item_count INTEGER NOT NULL CHECK (item_count BETWEEN 0 AND 1024),
  next_sequence INTEGER NOT NULL CHECK (next_sequence >= 1),
  logical_bytes INTEGER NOT NULL CHECK (logical_bytes BETWEEN 1 AND 4194304)
) STRICT;

CREATE TABLE acp_child_thread_turns (
  native_child_thread_id TEXT NOT NULL
    REFERENCES acp_child_thread_transcripts(native_child_thread_id) ON DELETE CASCADE,
  turn_ordinal INTEGER NOT NULL CHECK (turn_ordinal >= 0),
  turn_id TEXT NOT NULL,
  status TEXT NOT NULL,
  item_count INTEGER NOT NULL DEFAULT 0 CHECK (item_count >= 0),
  PRIMARY KEY (native_child_thread_id, turn_id),
  UNIQUE (native_child_thread_id, turn_ordinal)
) STRICT;

CREATE TABLE acp_child_thread_items (
  native_child_thread_id TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  item_ordinal INTEGER NOT NULL CHECK (item_ordinal >= 0),
  role TEXT CHECK (role IS NULL OR role IN ('user', 'assistant')),
  observed_sequence INTEGER,
  lifecycle TEXT NOT NULL,
  tool_state TEXT,
  payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
  encoded_bytes INTEGER NOT NULL CHECK (encoded_bytes > 0),
  PRIMARY KEY (native_child_thread_id, turn_id, item_id),
  FOREIGN KEY (native_child_thread_id, turn_id)
    REFERENCES acp_child_thread_turns(native_child_thread_id, turn_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_acp_child_thread_items_order
  ON acp_child_thread_items(native_child_thread_id, turn_id, item_ordinal);
