-- Rebuilds acp_turn_terminal_reasons to admit the 'usageLimit' kind and
-- optional resets_at_ms timestamp while preserving all existing rows verbatim.
CREATE TABLE acp_turn_terminal_reasons_v36 (
  project_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  runtime_epoch INTEGER NOT NULL CHECK (runtime_epoch > 0),
  kind TEXT NOT NULL CHECK (kind IN ('authRequired','harnessExited','protocolError','cancelledByUser','refusedVersion','timeout','usageLimit','other')),
  message TEXT CHECK (message IS NULL OR length(CAST(message AS BLOB)) BETWEEN 1 AND 8192),
  remediation TEXT CHECK (remediation IS NULL OR length(CAST(remediation AS BLOB)) BETWEEN 1 AND 8192),
  resets_at_ms INTEGER CHECK (resets_at_ms IS NULL OR resets_at_ms > 0),
  created_at INTEGER NOT NULL,
  PRIMARY KEY (session_id, runtime_epoch, turn_id),
  FOREIGN KEY (project_id, chat_id, session_id, turn_id, runtime_epoch)
    REFERENCES turns(project_id, chat_id, session_id, id, runtime_epoch) ON DELETE CASCADE
) STRICT;

INSERT INTO acp_turn_terminal_reasons_v36
  (project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,resets_at_ms,created_at)
SELECT project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,NULL,created_at
FROM acp_turn_terminal_reasons;

DROP TABLE acp_turn_terminal_reasons;
ALTER TABLE acp_turn_terminal_reasons_v36 RENAME TO acp_turn_terminal_reasons;
