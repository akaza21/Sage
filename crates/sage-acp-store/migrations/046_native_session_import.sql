-- Durable provenance and idempotent deduplication ledger for native sessions
-- imported from external coding harnesses (Claude Code, Codex, Antigravity, Pi).
-- Imported turns and items are materialized directly into `turns`/`items` under
-- runtime_epoch = 1 (state = 'exited', exit_kind = 'imported') so transcripts,
-- FTS5 search, thread_summaries, and native Fork/Rewind work identically to
-- Sage-native chats.
CREATE TABLE acp_import_sources (
  source_key TEXT PRIMARY KEY
    CHECK (length(CAST(source_key AS BLOB)) BETWEEN 3 AND 640),
  harness_id TEXT NOT NULL
    CHECK (length(CAST(harness_id AS BLOB)) BETWEEN 1 AND 128),
  binding_id TEXT NOT NULL
    CHECK (length(CAST(binding_id AS BLOB)) BETWEEN 1 AND 512),
  external_session_id TEXT NOT NULL
    CHECK (length(CAST(external_session_id AS BLOB)) BETWEEN 1 AND 512),
  source_path TEXT
    CHECK (source_path IS NULL OR length(CAST(source_path AS BLOB)) BETWEEN 1 AND 4096),
  source_cwd TEXT
    CHECK (source_cwd IS NULL OR length(CAST(source_cwd AS BLOB)) BETWEEN 1 AND 4096),
  resolved_project_id TEXT
    REFERENCES projects(id) ON DELETE SET NULL,
  chat_id TEXT
    REFERENCES chats(id) ON DELETE SET NULL,
  session_id TEXT
    REFERENCES agent_sessions(id) ON DELETE SET NULL,
  source_mtime_ms INTEGER NOT NULL CHECK (source_mtime_ms >= 0),
  source_size_bytes INTEGER NOT NULL CHECK (source_size_bytes >= 0),
  turns_imported INTEGER NOT NULL CHECK (turns_imported >= 0),
  items_imported INTEGER NOT NULL CHECK (items_imported >= 0),
  truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1)),
  purged INTEGER NOT NULL DEFAULT 0 CHECK (purged IN (0, 1)),
  imported_at INTEGER NOT NULL,
  UNIQUE (binding_id, external_session_id)
) STRICT;

CREATE INDEX idx_acp_import_sources_chat
  ON acp_import_sources(chat_id)
  WHERE chat_id IS NOT NULL;

CREATE INDEX idx_acp_import_sources_harness
  ON acp_import_sources(harness_id, imported_at DESC);

-- Mark provenance row as purged before the chat row is deleted (and before
-- `ON DELETE SET NULL` clears `chat_id`) so subsequent background scans do not
-- silently resurrect deleted history unless `include_deleted = true`.
CREATE TRIGGER trg_acp_import_sources_chat_del
BEFORE DELETE ON chats
BEGIN
  UPDATE acp_import_sources
  SET purged = 1, chat_id = NULL, session_id = NULL
  WHERE chat_id = OLD.id;
END;
