-- Stages reversible capacity admission for 10,000 threads across projects (#1430)
-- aligned with `LIMITS.durable` and Layout A (paged SQLite, #1429):
--   * widens `acp_project_usage` and `acp_store_usage` row-count CHECK bounds
--     while keeping all logical byte and physical 1 GiB SQLite ceilings intact;
--   * adds O(1) `thread_summary_counts` maintained atomically by triggers so
--     active and archived first-page summary reads scale O(1) at 10,000 roots.

CREATE TABLE acp_project_usage_v45 (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE RESTRICT,
  chat_count INTEGER NOT NULL CHECK (chat_count BETWEEN 0 AND 1024),
  session_count INTEGER NOT NULL CHECK (session_count BETWEEN 0 AND 4096),
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 65536),
  item_count INTEGER NOT NULL CHECK (item_count >= 0),
  fact_count INTEGER NOT NULL CHECK (fact_count >= 0),
  payload_bytes INTEGER NOT NULL CHECK (payload_bytes >= 0),
  revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO acp_project_usage_v45
  (project_id, chat_count, session_count, turn_count, item_count, fact_count, payload_bytes, revision)
SELECT project_id, chat_count, session_count, turn_count, item_count, fact_count, payload_bytes, revision
FROM acp_project_usage;

DROP TABLE acp_project_usage;
ALTER TABLE acp_project_usage_v45 RENAME TO acp_project_usage;

CREATE TABLE acp_store_usage_v45 (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  chat_count INTEGER NOT NULL CHECK (chat_count BETWEEN 0 AND 16384),
  session_count INTEGER NOT NULL CHECK (session_count BETWEEN 0 AND 65536),
  turn_count INTEGER NOT NULL CHECK (turn_count BETWEEN 0 AND 262144),
  item_count INTEGER NOT NULL CHECK (item_count BETWEEN 0 AND 524288),
  item_bytes INTEGER NOT NULL CHECK (item_bytes BETWEEN 0 AND 268435456),
  fact_count INTEGER NOT NULL CHECK (fact_count BETWEEN 0 AND 2000000),
  fact_bytes INTEGER NOT NULL CHECK (fact_bytes BETWEEN 0 AND 268435456),
  shared_payload_bytes INTEGER NOT NULL CHECK (shared_payload_bytes BETWEEN 0 AND 1073741824),
  revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO acp_store_usage_v45
  (singleton, chat_count, session_count, turn_count, item_count, item_bytes, fact_count, fact_bytes, shared_payload_bytes, revision)
SELECT singleton, chat_count, session_count, turn_count, item_count, item_bytes, fact_count, fact_bytes, shared_payload_bytes, revision
FROM acp_store_usage;

DROP TABLE acp_store_usage;
ALTER TABLE acp_store_usage_v45 RENAME TO acp_store_usage;

CREATE TABLE thread_summary_counts (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  active_roots INTEGER NOT NULL DEFAULT 0 CHECK (active_roots >= 0),
  archived_roots INTEGER NOT NULL DEFAULT 0 CHECK (archived_roots >= 0)
) STRICT;

INSERT INTO thread_summary_counts(project_id, active_roots, archived_roots)
SELECT project_id,
       SUM(CASE WHEN is_archived = 0 THEN 1 ELSE 0 END),
       SUM(CASE WHEN is_archived = 1 THEN 1 ELSE 0 END)
FROM thread_summaries
WHERE is_root = 1
GROUP BY project_id;

CREATE TRIGGER trg_tsc_ts_ins
AFTER INSERT ON thread_summaries
WHEN NEW.is_root = 1
BEGIN
  INSERT INTO thread_summary_counts(project_id, active_roots, archived_roots)
  VALUES (
    NEW.project_id,
    CASE WHEN NEW.is_archived = 0 THEN 1 ELSE 0 END,
    CASE WHEN NEW.is_archived = 1 THEN 1 ELSE 0 END
  )
  ON CONFLICT(project_id) DO UPDATE SET
    active_roots = active_roots + excluded.active_roots,
    archived_roots = archived_roots + excluded.archived_roots;
END;

CREATE TRIGGER trg_tsc_ts_del
AFTER DELETE ON thread_summaries
WHEN OLD.is_root = 1
BEGIN
  UPDATE thread_summary_counts
  SET active_roots = MAX(0, active_roots - CASE WHEN OLD.is_archived = 0 THEN 1 ELSE 0 END),
      archived_roots = MAX(0, archived_roots - CASE WHEN OLD.is_archived = 1 THEN 1 ELSE 0 END)
  WHERE project_id = OLD.project_id;
END;

CREATE TRIGGER trg_tsc_ts_upd_old
AFTER UPDATE OF project_id, is_root, is_archived ON thread_summaries
WHEN OLD.is_root = 1
  AND (NEW.is_root <> 1 OR NEW.project_id <> OLD.project_id OR NEW.is_archived <> OLD.is_archived)
BEGIN
  UPDATE thread_summary_counts
  SET active_roots = MAX(0, active_roots - CASE WHEN OLD.is_archived = 0 THEN 1 ELSE 0 END),
      archived_roots = MAX(0, archived_roots - CASE WHEN OLD.is_archived = 1 THEN 1 ELSE 0 END)
  WHERE project_id = OLD.project_id;
END;

CREATE TRIGGER trg_tsc_ts_upd_new
AFTER UPDATE OF project_id, is_root, is_archived ON thread_summaries
WHEN NEW.is_root = 1
  AND (OLD.is_root <> 1 OR NEW.project_id <> OLD.project_id OR NEW.is_archived <> OLD.is_archived)
BEGIN
  INSERT INTO thread_summary_counts(project_id, active_roots, archived_roots)
  VALUES (
    NEW.project_id,
    CASE WHEN NEW.is_archived = 0 THEN 1 ELSE 0 END,
    CASE WHEN NEW.is_archived = 1 THEN 1 ELSE 0 END
  )
  ON CONFLICT(project_id) DO UPDATE SET
    active_roots = active_roots + excluded.active_roots,
    archived_roots = archived_roots + excluded.archived_roots;
END;

CREATE TRIGGER trg_tsc_chats_before_del
BEFORE DELETE ON chats
BEGIN
  DELETE FROM thread_summaries WHERE chat_id = OLD.id;
END;
