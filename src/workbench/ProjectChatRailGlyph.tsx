import type { AgentRailTrailingState } from "./agentRailStatusView";

const GLYPH_LABELS = {
  unread: "Unread updates",
  working: "Working",
  recovering: "Recovering",
  waiting: "Needs attention",
} as const;

/** Status dot, spinner, or failure chip shown alongside a rail chat row. */
export function ProjectChatRailGlyph({
  state,
}: {
  state: AgentRailTrailingState | null;
}) {
  if (!state) return null;
  if (state.kind === "failed")
    return (
      <span className="project-chat__state project-chat__state--failed">
        {state.label}
      </span>
    );
  return (
    <span
      className={`project-chat__state project-chat__state--${state.kind}`}
      role="img"
      aria-label={GLYPH_LABELS[state.kind]}
    >
      {state.kind === "working" || state.kind === "recovering" ? (
        <span className="project-chat__working" aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
      ) : null}
    </span>
  );
}
