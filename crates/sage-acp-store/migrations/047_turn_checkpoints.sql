-- Hidden Git tree checkpoints captured per turn (via temporary GIT_INDEX_FILE,
-- never mutating the user's .git/index, HEAD, or stash) so file preview & restore
-- work uniformly across Claude Code, Codex, Antigravity, Pi, and Custom ACP.
CREATE TABLE acp_turn_checkpoints (
  turn_id TEXT PRIMARY KEY
    CHECK (length(CAST(turn_id AS BLOB)) BETWEEN 1 AND 512),
  project_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  root_id TEXT NOT NULL
    CHECK (length(CAST(root_id AS BLOB)) BETWEEN 1 AND 512),
  checkpoint_ref TEXT NOT NULL
    CHECK (checkpoint_ref LIKE 'refs/sage/checkpoints/%'
      AND length(CAST(checkpoint_ref AS BLOB)) <= 256),
  pre_tree_oid TEXT NOT NULL
    CHECK (length(pre_tree_oid) = 40 AND pre_tree_oid NOT GLOB '*[^0-9a-f]*'),
  post_tree_oid TEXT
    CHECK (post_tree_oid IS NULL OR (length(post_tree_oid) = 40 AND post_tree_oid NOT GLOB '*[^0-9a-f]*')),
  head_oid TEXT
    CHECK (head_oid IS NULL OR (length(head_oid) = 40 AND head_oid NOT GLOB '*[^0-9a-f]*')),
  created_at INTEGER NOT NULL,
  settled_at INTEGER,
  FOREIGN KEY (project_id, chat_id, session_id, turn_id)
    REFERENCES turns(project_id, chat_id, session_id, id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_turn_checkpoints_chat
  ON acp_turn_checkpoints(project_id, chat_id, created_at DESC);

CREATE INDEX idx_turn_checkpoints_root
  ON acp_turn_checkpoints(root_id, created_at ASC);

-- Admit cold `ready` fork-rebind continuation heads (already bound to a newly
-- forked truncated external session) alongside unstarted `created` resume links
-- so chained fork-and-rebind rewinds preserve continuation lineage cleanly.
DROP TRIGGER validate_agent_session_resume_link;
CREATE TRIGGER validate_agent_session_resume_link
BEFORE INSERT ON agent_sessions
WHEN NEW.resumes_session_id IS NOT NULL AND NOT (
  (
    (NEW.state = 'created' AND NEW.external_session_id IS NULL)
    OR (NEW.state = 'ready' AND NEW.residency = 'cold' AND NEW.external_session_id IS NOT NULL)
  ) AND EXISTS (
    SELECT 1
    FROM agent_sessions earlier
    WHERE earlier.id = NEW.resumes_session_id
      AND earlier.project_id = NEW.project_id
      AND earlier.chat_id = NEW.chat_id
      AND earlier.binding_id = NEW.binding_id
      AND earlier.ordinal < NEW.ordinal
      AND earlier.external_session_id IS NOT NULL
  )
)
BEGIN
  SELECT RAISE(ABORT, 'a resume link must name an earlier native session of the same chat');
END;
