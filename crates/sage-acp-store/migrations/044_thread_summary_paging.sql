-- Adds a compact indexed `thread_summaries` projection table with resumable
-- bounded backfill state and lightweight dirty-tracking triggers so active and
-- archived thread summaries can be keyset-paged without loading full history
-- (#1426). Production 512/4096 quota limits in migration 037 remain intact.

CREATE TABLE thread_summaries (
  chat_id TEXT PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL,
  root_chat_id TEXT NOT NULL,
  is_root INTEGER NOT NULL CHECK (is_root IN (0, 1)),
  is_archived INTEGER NOT NULL CHECK (is_archived IN (0, 1)),
  pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
  title TEXT NOT NULL,
  binding_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  activity_at INTEGER NOT NULL,
  latest_turn_state TEXT,
  latest_turn_terminal_reason TEXT,
  member_count INTEGER NOT NULL DEFAULT 1 CHECK (member_count >= 1),
  revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0)
) STRICT;

CREATE INDEX idx_thread_summaries_active
  ON thread_summaries(is_archived, is_root, updated_at DESC, chat_id ASC)
  WHERE is_root = 1;

CREATE INDEX idx_thread_summaries_project
  ON thread_summaries(project_id, is_archived, is_root, updated_at DESC, chat_id ASC)
  WHERE is_root = 1;

CREATE INDEX idx_thread_summaries_activity
  ON thread_summaries(is_archived, is_root, activity_at DESC, chat_id ASC)
  WHERE is_root = 1;

CREATE INDEX idx_thread_summaries_project_activity
  ON thread_summaries(project_id, is_archived, is_root, activity_at DESC, chat_id ASC)
  WHERE is_root = 1;

CREATE TABLE thread_summary_backfill_state (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  last_chat_id TEXT NOT NULL DEFAULT '',
  completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
) STRICT;

INSERT INTO thread_summary_backfill_state(singleton, last_chat_id, completed)
VALUES (1, '', CASE WHEN EXISTS(SELECT 1 FROM chats) THEN 0 ELSE 1 END);

CREATE TABLE thread_summary_dirty (
  chat_id TEXT PRIMARY KEY
) STRICT;

CREATE TRIGGER trg_ts_chats_ins
AFTER INSERT ON chats
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.id);
END;

CREATE TRIGGER trg_ts_chats_upd
AFTER UPDATE OF project_id, title, updated_at ON chats
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.id);
END;

CREATE TRIGGER trg_ts_chats_del
AFTER DELETE ON chats
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.id);
END;

CREATE TRIGGER trg_ts_chat_tabs_ins
AFTER INSERT ON chat_tabs
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;

CREATE TRIGGER trg_ts_chat_tabs_del
AFTER DELETE ON chat_tabs
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.chat_id);
END;

CREATE TRIGGER trg_ts_workbench_tabs_upd
AFTER UPDATE OF pinned, metadata_json ON workbench_tabs
WHEN NEW.kind = 'chat'
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.id);
END;

CREATE TRIGGER trg_ts_sessions_ins
AFTER INSERT ON agent_sessions
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;

CREATE TRIGGER trg_ts_turns_ins
AFTER INSERT ON turns
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;

CREATE TRIGGER trg_ts_turns_upd
AFTER UPDATE OF state, updated_at, terminal_at ON turns
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;

CREATE TRIGGER trg_ts_lineage_ins
AFTER INSERT ON chat_lineage
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.child_chat_id);
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.parent_chat_id);
END;

CREATE TRIGGER trg_ts_lineage_del
AFTER DELETE ON chat_lineage
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.child_chat_id);
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.parent_chat_id);
END;

CREATE TRIGGER trg_ts_delegated_ins
AFTER INSERT ON delegated_subthreads
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.child_chat_id);
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.parent_chat_id);
END;

CREATE TRIGGER trg_ts_delegated_del
AFTER DELETE ON delegated_subthreads
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.child_chat_id);
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (OLD.parent_chat_id);
END;

CREATE TRIGGER trg_ts_turn_undo_ins
AFTER INSERT ON session_facts
WHEN NEW.kind = 'turnUndone'
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;

CREATE TRIGGER trg_ts_term_reason_ins
AFTER INSERT ON acp_turn_terminal_reasons
BEGIN
  INSERT OR IGNORE INTO thread_summary_dirty(chat_id) VALUES (NEW.chat_id);
END;
