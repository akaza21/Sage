import { useSyncExternalStore } from "react";
import { agentRailHoverAge } from "./agentRailHoverAge";
import type { AgentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatRailGlyph } from "./ProjectChatActionMenu";

// One shared minute clock for row ages; it runs only while a row is shown.
let minuteNow = Date.now();
let minuteTimer: ReturnType<typeof setInterval> | undefined;
const minuteListeners = new Set<() => void>();

function subscribeMinute(listener: () => void) {
  minuteListeners.add(listener);
  if (!minuteTimer) {
    minuteNow = Date.now();
    minuteTimer = setInterval(() => {
      minuteNow = Date.now();
      minuteListeners.forEach((notify) => notify());
    }, 60_000);
  }
  return () => {
    minuteListeners.delete(listener);
    if (!minuteListeners.size) minuteTimer = void clearInterval(minuteTimer);
  };
}

/** A chat row's right slot: its age ("3m"), a spinner while running, a dot
 *  when it needs you, or a status chip on the focused row. */
export function ProjectChatTrailingState({
  awaitingApproval,
  focused,
  state,
  updatedAt,
}: {
  awaitingApproval: boolean;
  focused: boolean;
  state: AgentRailTrailingState | null;
  updatedAt?: number;
}) {
  const now = useSyncExternalStore(subscribeMinute, () => minuteNow);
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
