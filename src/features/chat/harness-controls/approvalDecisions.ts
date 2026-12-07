import type { AcpItem, PermissionDecision } from "../../../domain/acp";
import { acpDesktop } from "../../../services/acpDesktop";

type PermissionItem = Extract<AcpItem, { kind: "permissionRequest" }>;
/** When the user last pressed a key; live, read by useApprovalSlot. */
export let lastKeyAt = -Infinity;
let lastFocused: Element | null = null;
let tracking = false;
const onKey = () => {
  lastKeyAt = Date.now();
};
const onFocus = (e: FocusEvent) => {
  lastFocused = e.target instanceof Element ? e.target : null;
};

export function trackTyping() {
  if (tracking || typeof document === "undefined") return;
  tracking = true;
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("focusin", onFocus);
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    if (!tracking || typeof document === "undefined") return;
    document.removeEventListener("keydown", onKey, true);
    document.removeEventListener("focusin", onFocus);
    tracking = false;
  });
}

/** A field that is leaving stops being the focus an approval returns to. */
export function forgetFocusedField(field: Element | null) {
  if (lastFocused && lastFocused === field) lastFocused = null;
}

export function approvalFocusInReach(pane: Element | null) {
  const active = document.activeElement;
  const from =
    !active || active === document.body || active === document.documentElement
      ? lastFocused?.isConnected
        ? lastFocused
        : null
      : active;
  if (!from || from === document.body) return true;
  if (
    from.matches("input, textarea, select, iframe") ||
    (from as HTMLElement).isContentEditable ||
    !pane?.contains(from)
  )
    return false;
  return !!from.closest(".message-list, .acp-permission-prompt");
}

export const approvalHold = {
  at: -Infinity,
  denies: new Map<string, Promise<unknown>>(),
};

export function clearApprovalDecisions() {
  approvalHold.at = -Infinity;
  approvalHold.denies.clear();
}

export const resolveApproval = (
  item: PermissionItem,
  decision: PermissionDecision = "deny",
  extra?: { reason?: string; scope?: string },
) =>
  acpDesktop.resolvePermissionDecision({
    projectId: item.projectId,
    chatId: item.chatId,
    sessionId: item.sessionId,
    turnId: item.turnId,
    runtimeEpoch: item.runtimeEpoch,
    requestId: item.payload.requestId,
    decision,
    ...extra,
  });
