import { useSyncExternalStore } from "react";
import { subscribeDocumentVisibility } from "../../ui/useRetainedElement";
import { QuestionBadgeIcon } from "../../ui/QuestionBadgeIcon";
import type { AgentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatRailGlyph } from "./ProjectChatRailGlyph";

const MONTH_MS = 30 * 86_400_000;

export function agentRailHoverAge(updatedAt: number | undefined, now: number) {
  if (!updatedAt || !Number.isFinite(updatedAt) || now < updatedAt) return "";
  const minutes = Math.floor((now - updatedAt) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d`;
  const months = Math.floor((now - updatedAt) / MONTH_MS);
  return months < 12 ? `${months}mo` : `${Math.floor(months / 12)}y`;
}

// One shared minute clock for row ages; it runs only while a row is shown.
let minuteNow = Date.now();
let minuteTimer: ReturnType<typeof setInterval> | undefined;
let unsubVisibility: (() => void) | undefined;
const minuteListeners = new Set<() => void>();

function tickMinute() {
  if (document.hidden) return;
  minuteNow = Date.now();
  minuteListeners.forEach((f) => f());
}

function subscribeMinute(listener: () => void) {
  minuteListeners.add(listener);
  if (!minuteTimer) {
    minuteNow = Date.now();
    minuteTimer = setInterval(tickMinute, 60_000);
    unsubVisibility = subscribeDocumentVisibility(tickMinute);
  }
  return () => {
    minuteListeners.delete(listener);
    if (!minuteListeners.size) {
      minuteTimer = void clearInterval(minuteTimer);
      unsubVisibility?.();
      unsubVisibility = undefined;
    }
  };
}

/** A chat row's right slot: its age ("3m"), a question badge when waiting on
 *  user input, a spinner while running, a dot when it needs you, or a status chip. */
export function ProjectChatTrailingState({
  awaitingApproval,
  needsInput = false,
  focused,
  state,
  updatedAt,
}: {
  awaitingApproval: boolean;
  needsInput?: boolean;
  focused: boolean;
  state: AgentRailTrailingState | null;
  updatedAt?: number;
}) {
  const now = useSyncExternalStore(subscribeMinute, () => minuteNow);
  if (needsInput)
    return (
      <span
        className="project-chat__state project-chat__state--input"
        role="img"
        aria-label="Needs input"
        data-tooltip="Needs input"
      >
        <QuestionBadgeIcon size={16} />
      </span>
    );
  if (!awaitingApproval && !state) {
    const age = agentRailHoverAge(updatedAt, now);
    return age ? (
      <span className="project-chat__state project-chat__age">{age}</span>
    ) : null;
  }
  if (awaitingApproval)
    return (
      <span
        className="project-chat__state project-chat__approval-spinner"
        aria-hidden="true"
      >
        <span className="spinner agent-chat-chip__spinner" />
      </span>
    );
  if (focused && (state?.kind === "failed" || state?.kind === "waiting"))
    return (
      <span
        className={`project-chat__state project-chat__status-chip project-chat__status-chip--${state.kind}`}
      >
        {state.label}
      </span>
    );
  return <ProjectChatRailGlyph state={state} />;
}
