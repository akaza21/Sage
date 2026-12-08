import type { AcpChatPage, AcpMutationResult } from "../../../../domain/acp";
import type {
  AcpProjectionScope,
  ProjectionCommitDisposition,
} from "../state/acpProjectionStore";
import type { AcpActionContext } from "./acpActionTypes";
import { AcpDesktopError } from "../../../../services/acpDesktop";
import { harnessSignInFailures } from "../../../../services/acpHarnessDesktop";
import { currentSession } from "../turns/acpTurnState";

export const IDLE_ATTACHMENT_PROMPT = "Please respond to the attached context.";

export function typedError(error: unknown): AcpDesktopError {
  if (error instanceof AcpDesktopError) return error;
  return new AcpDesktopError({
    kind: "internal",
    message: "The ACP action failed safely.",
  });
}

export function sameScope(
  context: AcpActionContext | null,
  expected: AcpActionContext,
): context is AcpActionContext {
  return (
    context?.scope.projectId === expected.scope.projectId &&
    context.scope.projectGeneration === expected.scope.projectGeneration &&
    context.scope.chatId === expected.scope.chatId &&
    context.ownershipEpoch === expected.ownershipEpoch &&
    context.commandProjectGeneration === expected.commandProjectGeneration
  );
}

export function createActionProjectionCommit(dependencies: {
  getContext: () => AcpActionContext | null;
  applyAuthoritativePage: (
    scope: AcpProjectionScope,
    page: AcpChatPage,
  ) => ProjectionCommitDisposition;
}) {
  return (
    captured: AcpActionContext,
    result: AcpMutationResult,
  ): AcpChatPage | null => {
    const current = dependencies.getContext();
    if (!sameScope(current, captured)) return null;
    const previous = current.page;
    const incoming = result.projection;
    const previousEpoch = currentSession(previous)?.runtimeEpoch;
    const incomingEpoch = currentSession(incoming)?.runtimeEpoch;
    const page =
      !incoming.goal &&
      previous.goal &&
      previous.currentSessionId === incoming.currentSessionId &&
      previousEpoch &&
      previousEpoch === incomingEpoch
        ? { ...incoming, goal: previous.goal }
        : incoming;
    const disposition = dependencies.applyAuthoritativePage(
      captured.scope,
      page,
    );
    if (disposition !== "accepted") return null;
    harnessSignInFailures.page(page);
    return page;
  };
}
