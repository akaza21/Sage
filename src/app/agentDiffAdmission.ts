import {
  agentDiffKey,
  parseAgentDiffRef,
  type AgentDiffRef,
} from "../domain/agentDiff";
import type { AcpChatPage, TurnProjection } from "../domain/acpProjection";
import { acpProjectionStoreFor } from "./acpProjectionRegistry";
import { snapshotProjectionRevision } from "./snapshotProjection";
import type { AgentDiffAdmissionState } from "../shared/state/featureAdapters";

export { snapshotProjectionRevision } from "./snapshotProjection";
export { snapshotTabIsPresent } from "./snapshotTabPresence";

type EditSummaryProjector = (
  page: AcpChatPage,
  turn: TurnProjection,
) => { changes: readonly { diffRef?: AgentDiffRef }[] };

let editSummaryProjector: EditSummaryProjector | null = null;

export function setAgentEditSummaryProjector(
  projector: EditSummaryProjector,
): void {
  editSummaryProjector = projector;
}

export function selectedSnapshotIsCurrent(
  state: AgentDiffAdmissionState,
  value: AgentDiffRef,
): boolean {
  const ref = parseAgentDiffRef(value);
  if (!ref || snapshotProjectionRevision(state, ref) === null) return false;
  const page = acpProjectionStoreFor(ref.chatId).getState().page;
  const turn = page?.turns.find((candidate) => candidate.id === ref.turnId);
  if (!page || !turn || !editSummaryProjector) return false;
  return editSummaryProjector(page, turn).changes.some(
    (change) =>
      change.diffRef && agentDiffKey(change.diffRef) === agentDiffKey(ref),
  );
}
