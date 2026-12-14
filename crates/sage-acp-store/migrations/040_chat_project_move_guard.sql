-- Allows atomic in-transaction chat project moves (private chat -> user project)
-- to retarget `project_id` across session-owned tables without dropping or
-- recreating immutability triggers at runtime.
CREATE TABLE acp_chat_project_moves (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  source_project_id TEXT NOT NULL,
  target_project_id TEXT NOT NULL,
  chat_id TEXT NOT NULL
) STRICT;

DROP TRIGGER deny_agent_session_identity_mutation;
CREATE TRIGGER deny_agent_session_identity_mutation
BEFORE UPDATE ON agent_sessions
WHEN OLD.id IS NOT NEW.id OR
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR
  OLD.chat_id IS NOT NEW.chat_id OR OLD.ordinal IS NOT NEW.ordinal OR
  OLD.binding_id IS NOT NEW.binding_id OR OLD.binding_digest IS NOT NEW.binding_digest OR
  OLD.harness_version IS NOT NEW.harness_version OR OLD.model_id IS NOT NEW.model_id OR
  OLD.legacy IS NOT NEW.legacy OR OLD.created_at IS NOT NEW.created_at OR
  (
    (OLD.external_session_id IS NOT NEW.external_session_id OR
     OLD.capabilities_json IS NOT NEW.capabilities_json) AND NOT (
      (
        OLD.state = 'starting' AND NEW.state = 'ready' AND
        OLD.external_session_id IS NULL AND NEW.external_session_id IS NOT NULL AND
        OLD.capabilities_json = '{"schemaVersion":1,"protocolVersion":"pending","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":false,"cancel":false,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}' AND
        NEW.capabilities_json IS NOT OLD.capabilities_json
      ) OR (
        OLD.state = 'recovering' AND NEW.state = 'ready' AND
        OLD.external_session_id IS NEW.external_session_id AND
        json_valid(NEW.capabilities_json)
      ) OR (
        OLD.state IN ('ready', 'active') AND NEW.state IS OLD.state AND
        OLD.external_session_id IS NEW.external_session_id AND
        json_valid(NEW.capabilities_json)
      )
    )
  )
BEGIN
  SELECT RAISE(ABORT, 'agent session identity is immutable');
END;

DROP TRIGGER deny_runtime_epoch_identity_mutation;
CREATE TRIGGER deny_runtime_epoch_identity_mutation
BEFORE UPDATE ON session_runtime_epochs
WHEN (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR OLD.chat_id IS NOT NEW.chat_id OR
  OLD.session_id IS NOT NEW.session_id OR OLD.runtime_epoch IS NOT NEW.runtime_epoch OR
  OLD.artifact_digest IS NOT NEW.artifact_digest OR OLD.started_at IS NOT NEW.started_at
BEGIN
  SELECT RAISE(ABORT, 'runtime epoch identity is immutable');
END;

DROP TRIGGER deny_turn_identity_mutation;
CREATE TRIGGER deny_turn_identity_mutation
BEFORE UPDATE ON turns
WHEN OLD.id IS NOT NEW.id OR
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR
  OLD.chat_id IS NOT NEW.chat_id OR OLD.session_id IS NOT NEW.session_id OR
  OLD.runtime_epoch IS NOT NEW.runtime_epoch OR OLD.ordinal IS NOT NEW.ordinal OR
  OLD.client_intent_id IS NOT NEW.client_intent_id OR OLD.created_at IS NOT NEW.created_at
BEGIN
  SELECT RAISE(ABORT, 'turn identity is immutable');
END;

DROP TRIGGER deny_terminal_item_mutation;
CREATE TRIGGER deny_terminal_item_mutation
BEFORE UPDATE ON items
WHEN OLD.lifecycle IN ('completed', 'failed', 'cancelled', 'unsupported') AND (
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR OLD.chat_id IS NOT NEW.chat_id OR
  OLD.session_id IS NOT NEW.session_id OR OLD.turn_id IS NOT NEW.turn_id OR
  OLD.runtime_epoch IS NOT NEW.runtime_epoch OR OLD.ordinal IS NOT NEW.ordinal OR
  OLD.origin IS NOT NEW.origin OR OLD.activity_id IS NOT NEW.activity_id OR
  OLD.kind IS NOT NEW.kind OR OLD.lifecycle IS NOT NEW.lifecycle OR
  OLD.tool_state IS NOT NEW.tool_state OR OLD.external_item_id IS NOT NEW.external_item_id OR
  OLD.payload_json IS NOT NEW.payload_json OR OLD.payload_bytes IS NOT NEW.payload_bytes OR
  OLD.payload_digest IS NOT NEW.payload_digest OR OLD.revision IS NOT NEW.revision OR
  OLD.created_at IS NOT NEW.created_at OR OLD.updated_at IS NOT NEW.updated_at OR
  OLD.terminal_at IS NOT NEW.terminal_at
)
BEGIN
  SELECT RAISE(ABORT, 'terminal item is immutable; identical duplicate is a no-op');
END;

DROP TRIGGER deny_activity_identity_mutation;
CREATE TRIGGER deny_activity_identity_mutation
BEFORE UPDATE ON session_activities
WHEN OLD.id IS NOT NEW.id OR
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR
  OLD.chat_id IS NOT NEW.chat_id OR OLD.session_id IS NOT NEW.session_id OR
  OLD.turn_id IS NOT NEW.turn_id OR OLD.runtime_epoch IS NOT NEW.runtime_epoch OR
  OLD.external_activity_id IS NOT NEW.external_activity_id OR
  OLD.activity_kind IS NOT NEW.activity_kind OR
  OLD.parent_activity_id IS NOT NEW.parent_activity_id OR
  OLD.parent_item_id IS NOT NEW.parent_item_id OR OLD.role IS NOT NEW.role OR
  OLD.depth IS NOT NEW.depth OR OLD.observed_sequence IS NOT NEW.observed_sequence OR
  OLD.provenance_json IS NOT NEW.provenance_json OR OLD.created_at IS NOT NEW.created_at
BEGIN
  SELECT RAISE(ABORT, 'harness activity identity is immutable');
END;

DROP TRIGGER deny_terminal_activity_mutation;
CREATE TRIGGER deny_terminal_activity_mutation
BEFORE UPDATE ON session_activities
WHEN OLD.lifecycle IN ('completed', 'failed', 'cancelled', 'unsupported') AND (
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR OLD.chat_id IS NOT NEW.chat_id OR
  OLD.session_id IS NOT NEW.session_id OR OLD.turn_id IS NOT NEW.turn_id OR
  OLD.runtime_epoch IS NOT NEW.runtime_epoch OR
  OLD.external_activity_id IS NOT NEW.external_activity_id OR
  OLD.activity_kind IS NOT NEW.activity_kind OR
  OLD.parent_activity_id IS NOT NEW.parent_activity_id OR
  OLD.parent_item_id IS NOT NEW.parent_item_id OR OLD.role IS NOT NEW.role OR
  OLD.lifecycle IS NOT NEW.lifecycle OR OLD.depth IS NOT NEW.depth OR
  OLD.observed_sequence IS NOT NEW.observed_sequence OR
  OLD.provenance_json IS NOT NEW.provenance_json OR OLD.revision IS NOT NEW.revision OR
  OLD.created_at IS NOT NEW.created_at OR OLD.updated_at IS NOT NEW.updated_at OR
  OLD.terminal_at IS NOT NEW.terminal_at
)
BEGIN
  SELECT RAISE(ABORT, 'terminal harness activity is immutable');
END;

DROP TRIGGER deny_server_request_identity_mutation;
CREATE TRIGGER deny_server_request_identity_mutation
BEFORE UPDATE ON server_requests
WHEN OLD.id IS NOT NEW.id OR
  (OLD.project_id IS NOT NEW.project_id AND NOT EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )) OR
  OLD.chat_id IS NOT NEW.chat_id OR OLD.session_id IS NOT NEW.session_id OR
  OLD.turn_id IS NOT NEW.turn_id OR OLD.runtime_epoch IS NOT NEW.runtime_epoch OR
  OLD.binding_digest IS NOT NEW.binding_digest OR
  OLD.external_request_id IS NOT NEW.external_request_id OR OLD.kind IS NOT NEW.kind OR
  OLD.payload_digest_version IS NOT NEW.payload_digest_version OR
  OLD.payload_digest IS NOT NEW.payload_digest OR
  OLD.normalized_payload_json IS NOT NEW.normalized_payload_json OR
  OLD.created_at IS NOT NEW.created_at
BEGIN
  SELECT RAISE(ABORT, 'server request identity is immutable');
END;

DROP TRIGGER deny_fact_update;
CREATE TRIGGER deny_fact_update
BEFORE UPDATE ON session_facts
WHEN NOT (
  OLD.project_id IS NOT NEW.project_id AND
  OLD.chat_id IS NEW.chat_id AND OLD.session_id IS NEW.session_id AND
  OLD.sequence IS NEW.sequence AND OLD.turn_id IS NEW.turn_id AND
  OLD.kind IS NEW.kind AND OLD.payload_json IS NEW.payload_json AND
  OLD.payload_bytes IS NEW.payload_bytes AND OLD.payload_digest IS NEW.payload_digest AND
  OLD.projection_revision IS NEW.projection_revision AND OLD.created_at IS NEW.created_at AND
  EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )
)
BEGIN
  SELECT RAISE(ABORT, 'session facts are append-only');
END;

DROP TRIGGER deny_file_change_snapshot_mutation;
CREATE TRIGGER deny_file_change_snapshot_mutation
BEFORE UPDATE ON acp_file_change_snapshots
WHEN NOT (
  OLD.project_id IS NOT NEW.project_id AND
  OLD.item_id IS NEW.item_id AND OLD.chat_id IS NEW.chat_id AND
  OLD.session_id IS NEW.session_id AND OLD.turn_id IS NEW.turn_id AND
  OLD.runtime_epoch IS NEW.runtime_epoch AND OLD.diff_ordinal IS NEW.diff_ordinal AND
  OLD.snapshot_revision IS NEW.snapshot_revision AND OLD.root_id IS NEW.root_id AND
  OLD.relative_path IS NEW.relative_path AND OLD.old_blob IS NEW.old_blob AND
  OLD.new_blob IS NEW.new_blob AND OLD.old_bytes IS NEW.old_bytes AND
  OLD.new_bytes IS NEW.new_bytes AND OLD.content_digest IS NEW.content_digest AND
  OLD.created_at IS NEW.created_at AND
  EXISTS (
    SELECT 1 FROM acp_chat_project_moves m
    WHERE m.singleton = 1
      AND m.source_project_id = OLD.project_id
      AND m.target_project_id = NEW.project_id
      AND m.chat_id = OLD.chat_id
  )
)
BEGIN
  SELECT RAISE(ABORT, 'file change snapshot revisions are immutable');
END;
