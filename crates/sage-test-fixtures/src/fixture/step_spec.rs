use serde_json::Value;

use super::FixtureError;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StepOwner {
    Process,
    Wire,
    HostOracle,
}

pub(super) fn classify(op: &str) -> Result<StepOwner, FixtureError> {
    match op {
        "delayUntilIntentChanges" | "exit" | "pauseMs" | "spawnFixtureChildren" | "spawnTree" => {
            Ok(StepOwner::Process)
        }
        "awaitClient"
        | "closeNativeStdin"
        | "closeStdin"
        | "closeStdout"
        | "emitBoundedJson"
        | "emitCapabilityToken"
        | "emitExternalId"
        | "emitKnownFrame"
        | "emitMalformed"
        | "emitMetadata"
        | "emitModels"
        | "emitPermissionPayload"
        | "emitRpcMethod"
        | "emitSizedFrame"
        | "emitStderrLine"
        | "fillStderrRing"
        | "readPromptBytes"
        | "readRequestBytes" => Ok(StepOwner::Wire),
        "advanceDelivery"
        | "commitDecline"
        | "crashRestartEach"
        | "deleteChatLineage"
        | "deleteRuntimeEpoch"
        | "dispatchCancel"
        | "exerciseRedactionSinks"
        | "fillEgressControl"
        | "fillEgressData"
        | "fillJournalControl"
        | "fillJournalData"
        | "fillDriverData"
        | "injectEncodingFailure"
        | "injectQueueFailure"
        | "injectSqliteFailure"
        | "injectStdinFailure"
        | "insertActivity"
        | "insertAgentSession"
        | "insertChatHead"
        | "insertChatLineage"
        | "insertItem"
        | "insertResolvedRequest"
        | "insertRuntimeEpoch"
        | "insertServerRequest"
        | "insertTerminalAgentSession"
        | "insertTerminalTurn"
        | "inspectCsp"
        | "launchShape"
        | "mapNativePath"
        | "migrateSession"
        | "normalizeError"
        | "normalizeItem"
        | "normalizeTool"
        | "normalizeUnsupported"
        | "openVerifiedArtifact"
        | "persistActivities"
        | "persistActivity"
        | "persistActivityProvenance"
        | "persistCapabilitySnapshot"
        | "persistCollaboration"
        | "persistItems"
        | "readActivityPage"
        | "readPage"
        | "receivePermissionRequest"
        | "reloadSession"
        | "replaceArtifactPath"
        | "reserveRpc"
        | "reserveRuntimeTasks"
        | "reserveServerRequests"
        | "restart"
        | "retainTerminalTail"
        | "runMigration"
        | "runMigrationFailpoint"
        | "sendPrompt"
        | "spawnFromVerifiedHandle"
        | "terminalizeActivity"
        | "terminalizeSession"
        | "updateActivity"
        | "updateAgentSession"
        | "updateChatHead"
        | "updateChatLineage"
        | "updateServerRequest"
        | "updateTurn" => Ok(StepOwner::HostOracle),
        _ => Err(FixtureError::UnknownStep),
    }
}

pub(super) fn field_str<'a>(step: &'a Value, field: &str) -> Result<&'a str, FixtureError> {
    step.get(field)
        .and_then(Value::as_str)
        .ok_or(FixtureError::InvalidArguments)
}

pub(super) fn field_u64(step: &Value, field: &str) -> Result<u64, FixtureError> {
    step.get(field)
        .and_then(Value::as_u64)
        .ok_or(FixtureError::InvalidArguments)
}
