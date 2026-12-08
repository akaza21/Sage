import {
  readOpenProject,
  readProjectTransitioning,
  readWorkbenchTabs,
} from "../../app/workbenchReads";
import type { AcpChatStatus, TurnState } from "../../domain/acp";
import type { SessionStatus } from "../../domain/chat";
import { setWorkbenchTabs } from "../state/railLazySelectors";
import { setAgentRailAttention } from "./agentRailInteractions";

export function railStatusForTurn(state?: TurnState): SessionStatus {
  if (!state) return "idle";
  if (state === "completed") return "complete";
  if (state === "failed" || state === "deliveryUnknown") return "failed";
  if (state === "interrupted" || state === "cancelled") return "idle";
  if (state === "waitingApproval" || state === "waitingUser") return "waiting";
  return "working";
}

export function mirrorAgentRailStatuses(pages: readonly AcpChatStatus[]) {
  if (pages.length === 0) return;
  const project = readOpenProject();
  if (readProjectTransitioning() || !project) return;
  const byId = new Map<string, AcpChatStatus>();
  for (const page of pages) {
    if (page.projectId === project.id) byId.set(page.chatId, page);
  }
  if (byId.size === 0) return;
  let changed = false;
  const nextTabs = readWorkbenchTabs().map((tab) => {
    if (tab.kind !== "chat") return tab;
    const page = byId.get(tab.id);
    if (!page) return tab;
    const turn = page.latestTurn;
    // A settled turn whose background work still runs reads as working.
    const status = turn?.background
      ? "working"
      : railStatusForTurn(turn?.state);
    setAgentRailAttention(
      page.chatId,
      turn?.state === "waitingApproval"
        ? "approval"
        : turn?.state === "waitingUser"
          ? "input"
          : turn?.signIn && "signIn",
    );
    const metadataChanged = tab.title !== page.title || tab.status !== status;
    const updatedAt = turn
      ? Math.max(
          tab.updatedAt ?? 0,
          turn.createdAt,
          turn.terminalAt ?? 0,
          metadataChanged ? turn.updatedAt : 0,
        )
      : tab.updatedAt;
    // The latest Turn's finish time is the read watermark; a running Turn
    // keeps the last one so the chat cannot turn Unread mid-run.
    const finishedAt =
      turn?.terminalAt != null && !turn.background
        ? Math.max(tab.finishedAt ?? 0, turn.terminalAt)
        : tab.finishedAt;
    if (
      !metadataChanged &&
      updatedAt === tab.updatedAt &&
      finishedAt === tab.finishedAt
    )
      return tab;
    changed = true;
    return { ...tab, title: page.title, status, updatedAt, finishedAt };
  });
  if (changed) setWorkbenchTabs(nextTabs);
}

export function mirrorAgentRailStatus(page: AcpChatStatus) {
  mirrorAgentRailStatuses([page]);
}
