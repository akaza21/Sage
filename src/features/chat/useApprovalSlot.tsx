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
let lastKeyAt = -Infinity;
let lastFocused: Element | null = null;
let tracking = false;
const onKey = () => {
  lastKeyAt = Date.now();
};
const onFocus = (e: FocusEvent) => {
  lastFocused = e.target instanceof Element ? e.target : null;
};

function trackTyping() {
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
          approvalHold.denies.set(item.id, sent);
          if (approvalHold.denies.size > 32)
            approvalHold.denies.delete(
              approvalHold.denies.keys().next().value!,
            );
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
  static getDerivedStateFromError = () => ({ failed: true });
  componentDidCatch() {
    this.props.onError();
  }
  render() {
    return this.state.failed ? null : this.props.children;
  }
}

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
    () =>
      Date.now() - lastKeyAt >= 500 &&
      approvalFocusInReach(
        composerRef.current?.closest(".chat-surface") ?? null,
      ),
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
  const shared = {
    fallback,
    onLoadFailed: giveWay,
    items: pending,
    focused,
    canTakeFocus,
    onCancelTurn,
  };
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
            item={first}
            userInput={first.payload.userInput}
            {...shared}
          />
        ) : (
          <ApprovalPart part="PermissionPrompt" {...shared} />
        )}
      </ApprovalBoundary>
    ),
  };
}
