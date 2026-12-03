import {
  Component,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import type {
  AcpItem,
  PermissionDecision,
  TurnProjection,
} from "../../domain/acp";
import { acpDesktop } from "../../services/acpDesktop";
import { awaitingPermission } from "./acp/statusSemantics";
import { Notice } from "../../ui/Notice";
import {
  setChatAwaitingApproval,
  setChatAwaitingInput,
} from "./acp/awaitingApproval";
import { ApprovalPart, QuestionPart } from "./lazyParts";

type PermissionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

/** A keypress this recent means the person is typing; never steal focus. */
const TYPING_HOLD_MS = 500;
let lastKeyAt = Number.NEGATIVE_INFINITY;
let lastFocused: Element | null = null;
let tracking = false;

const onTypingKeyDown = () => {
  lastKeyAt = Date.now();
};

const onTypingFocusIn = (event: FocusEvent) => {
  lastFocused = event.target instanceof Element ? event.target : null;
};

function trackTyping() {
  if (tracking || typeof document === "undefined") return;
  tracking = true;
  document.addEventListener("keydown", onTypingKeyDown, true);
  document.addEventListener("focusin", onTypingFocusIn);
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    if (tracking && typeof document !== "undefined") {
      document.removeEventListener("keydown", onTypingKeyDown, true);
      document.removeEventListener("focusin", onTypingFocusIn);
      tracking = false;
    }
  });
}

const typesInto = (element: Element) =>
  element.matches("input, textarea, select, iframe") ||
  (element as HTMLElement).isContentEditable;

// A focus that just fell to the body counts as the element it fell from while
// that element is still in the document.
export function approvalFocusInReach(pane: Element | null) {
  const active = document.activeElement;
  const fellFrom = lastFocused && lastFocused.isConnected ? lastFocused : null;
  const from =
    !active || active === document.body || active === document.documentElement
      ? fellFrom
      : active;
  if (!from || from === document.body) return true;
  if (typesInto(from) || !pane?.contains(from)) return false;
  return !!from.closest(".message-list, .acp-permission-prompt");
}

function approvalFocusAllowed(composer: HTMLElement | null) {
  return (
    Date.now() - lastKeyAt >= TYPING_HOLD_MS &&
    approvalFocusInReach(composer?.closest(".chat-surface") ?? null)
  );
}

// The last decision's time, and each fallback Deny by item id, so the loaded
// card never focuses Allow for that request.
export const approvalHold = {
  at: Number.NEGATIVE_INFINITY,
  denies: new Map<string, Promise<unknown>>(),
};

export function clearApprovalDecisions() {
  approvalHold.at = Number.NEGATIVE_INFINITY;
  approvalHold.denies.clear();
}

export function resolveApproval(
  item: PermissionItem,
  decision: PermissionDecision = "deny",
  extra?: { reason?: string; scope?: string },
) {
  return acpDesktop.resolvePermissionDecision({
    projectId: item.projectId,
    chatId: item.chatId,
    sessionId: item.sessionId,
    turnId: item.turnId,
    runtimeEpoch: item.runtimeEpoch,
    requestId: item.payload.requestId,
    decision,
    ...extra,
  });
}

function ApprovalFallback({
  item,
  onCancelTurn,
}: {
  item: PermissionItem;
  onCancelTurn?: () => void;
}) {
  const [state, setState] = useState<"idle" | "sending" | "failed">("idle");
  return (
    <section
      className="acp-permission-prompt"
      role="group"
      aria-label="Permission request"
      aria-busy="true"
    >
      <p>Loading the approval…</p>
      {state === "failed" ? (
        <p className="acp-permission__error" role="alert">
          The denial could not be sent. Try again, or stop the turn.
        </p>
      ) : null}
      {onCancelTurn ? (
        <button type="button" aria-label="Stop turn" onClick={onCancelTurn}>
          Stop
        </button>
      ) : null}
      <button
        type="button"
        disabled={state === "sending"}
        onClick={() => {
          if (state === "sending") return;
          setState("sending");
          approvalHold.at = Date.now();
          const sent = resolveApproval(item);
          const { denies } = approvalHold;
          denies.set(item.id, sent);
          if (denies.size > 32) denies.delete(denies.keys().next().value!);
          sent.catch(() => setState("failed"));
        }}
      >
        Deny
      </button>
    </section>
  );
}

class ApprovalBoundary extends Component<
  { onError: () => void; children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  componentDidCatch() {
    this.props.onError();
  }
  render() {
    return this.state.failed ? null : this.props.children;
  }
}

// The card sits above the composer, which stays mounted and usable (Stop,
// typing that queues); a card failure leaves a notice in its place.
export function useApprovalSlot(
  turn: TurnProjection | null | undefined,
  chatId: string | null,
  composerRef: RefObject<HTMLTextAreaElement | null>,
  {
    focused = true,
    onCancelTurn,
  }: { focused?: boolean; onCancelTurn?: () => void } = {},
): { awaiting: boolean; slot: ReactNode } {
  trackTyping();
  const pending = turn?.items.filter(awaitingPermission) ?? [];
  const first = pending[0];
  const awaiting = !!first;
  const [failedFor, setFailedFor] = useState<string | null>(null);
  const failed = awaiting && failedFor === first.id;
  const wasAwaiting = useRef(false);
  const canTakeFocus = useCallback(
    () => approvalFocusAllowed(composerRef.current),
    [composerRef],
  );
  useEffect(
    () => () => {
      if (lastFocused && lastFocused === composerRef.current)
        lastFocused = null;
    },
    [composerRef],
  );
  const awaitingInput = !!first?.payload.userInput;
  const awaitingApproval = awaiting && !awaitingInput;
  useEffect(() => {
    if (!chatId) return;
    setChatAwaitingApproval(chatId, awaitingApproval);
    setChatAwaitingInput(chatId, awaitingInput);
    return () => {
      setChatAwaitingApproval(chatId, false);
      setChatAwaitingInput(chatId, false);
    };
  }, [chatId, awaitingApproval, awaitingInput]);
  const holdsSlot = awaiting && !failed;
  useEffect(() => {
    if (
      wasAwaiting.current &&
      !holdsSlot &&
      document.activeElement === document.body
    )
      composerRef.current?.focus();
    wasAwaiting.current = holdsSlot;
  }, [holdsSlot, composerRef]);
  const giveWay = () => first && setFailedFor(first.id);
  const fallback = (
    <ApprovalFallback item={first!} onCancelTurn={onCancelTurn} />
  );
  return {
    awaiting: holdsSlot,
    slot: !first ? null : failed ? (
      <Notice
        identity={`approval-load:${first.id}`}
        severity="blocking"
        message="The approval could not load. Stop the turn, or reopen the chat to try again."
      />
    ) : (
      <ApprovalBoundary key={first.id} onError={giveWay}>
        {first.payload.userInput ? (
          <QuestionPart
            part="UserInputPrompt"
            fallback={fallback}
            onLoadFailed={giveWay}
            item={first}
            userInput={first.payload.userInput}
            items={pending}
            focused={focused}
            canTakeFocus={canTakeFocus}
            onCancelTurn={onCancelTurn}
          />
        ) : (
          <ApprovalPart
            part="PermissionPrompt"
            fallback={fallback}
            onLoadFailed={giveWay}
            items={pending}
            focused={focused}
            canTakeFocus={canTakeFocus}
            onCancelTurn={onCancelTurn}
          />
        )}
      </ApprovalBoundary>
    ),
  };
}
