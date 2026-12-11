import { useState } from "react";
import type { PermissionDecision } from "../../../domain/acp";
import type { AcpSessionConfig } from "../../../domain/acp/acpSessionConfig";
import type { HarnessDefinition } from "../../../domain/harness";
import {
  governedPlanMode,
  type SessionAccessMode,
} from "../../../domain/sessionAccessMode";
import type { PlanAccessTarget } from "../composer/chatComposerRegionProps";
import type { ControlledDraftPickers } from "../composer/chatComposerRegionProps";
import type { EndedPage } from "../endedSession";

/**
 * The "+" menu's Plan mode where access modes carry session modes, and the
 * confirmation it opens the access menu on. The confirmation is held by
 * this composer and lasts only while its access menu stays open on the same
 * binding, chat and session, so a dismissal or another target drops it.
 */
export function usePlanAccess({
  harness,
  available,
  draftChatId,
  liveSessionId,
  draftPickers,
  endedPage,
  sessionConfig,
  accessOpen,
  openAccess,
}: {
  harness: HarnessDefinition | undefined;
  available: boolean;
  draftChatId?: string;
  liveSessionId?: string;
  /** The new-chat draft, whose own access the "+" menu's Plan mode drives. */
  draftPickers?: ControlledDraftPickers;
  endedPage?: EndedPage;
  sessionConfig: AcpSessionConfig | null;
  accessOpen: boolean;
  openAccess: () => void;
}) {
  // A binding id and Sage ids never contain a comma.
  const target = String([
    harness?.bindingId,
    draftChatId,
    sessionConfig?.sageAgentSessionId ?? liveSessionId,
  ]);
  const [held, setHeld] = useState<{
    target: string;
    mode: SessionAccessMode;
  } | null>(null);
  const kept = held && accessOpen && held.target === target ? held : null;
  if (held && !kept) setHeld(null);
  const planAccess: PlanAccessTarget | undefined =
    available &&
    harness?.bindingId &&
    governedPlanMode(harness.accessModes) &&
    (draftChatId ||
      draftPickers ||
      (sessionConfig && !sessionConfig.removed) ||
      (!sessionConfig && liveSessionId))
      ? {
          bindingId: harness.bindingId,
          chatId: draftChatId,
          liveSessionId,
          endedPage,
          sessionConfig,
          capabilities: harness.accessModes,
          onOpenAccess: (mode) => {
            if (mode) setHeld({ target, mode });
            openAccess();
          },
        }
      : undefined;
  return { planAccess, confirmation: kept?.mode ?? null };
}

/**
 * An approved mode switch (a plan) leaves plan mode, so a chat in Plan
 * access follows it: to asking before edits, or to accepting edits when the
 * person chose that. Otherwise the chat's next message would put the agent
 * back into plan mode. The access store loads only when this runs.
 */
export async function leavePlanAccess(
  sessionId: string,
  decision: PermissionDecision,
): Promise<void> {
  const next =
    decision === "allowOnce"
      ? "ask"
      : decision === "allowAlways"
        ? "acceptEdits"
        : null;
  if (!next) return;
  // A chunk that fails to load leaves the access as it was.
  const access = await import("../state/sessionAccessActions").catch(
    () => null,
  );
  if (!access) return;
  const { chooseChatAccess, loadChatAccess, useChatAccessStore } = access;
  if (!(sessionId in useChatAccessStore.getState().modes))
    await loadChatAccess(sessionId);
  if (useChatAccessStore.getState().modes[sessionId] !== "plan") return;
  await chooseChatAccess(sessionId, next);
}
