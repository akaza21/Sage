import { lazy, Suspense } from "react";
import { MermaidFigureBoundary } from "../features/chat/acp/MermaidFigureBoundary";
import type { AgentPaneView } from "./agentPaneViews";

const BackgroundTaskOutput = lazy(() =>
  import("./BackgroundTaskOutput").then((module) => ({
    default: module.BackgroundTaskOutput,
  })),
);

const SubagentPaneView = lazy(() =>
  import("./SubagentSurface").then((module) => ({
    default: module.SubagentPaneView,
  })),
);

/**
 * A diagram opens at full pane width; a subagent's transcript and a
 * background task's output read from what the harness reported.
 */
export function AgentPaneViewCanvas({ view }: { view: AgentPaneView }) {
  return (
    <section
      className={`agent-pane-view agent-pane-view--${view.kind}`}
      aria-label={view.title}
    >
      {view.kind === "diagram" && view.source !== undefined ? (
        <MermaidFigureBoundary source={view.source} />
      ) : view.kind === "backgroundTask" && view.source ? (
        <Suspense fallback={<p role="status">Loading task output…</p>}>
          <BackgroundTaskOutput chatId={view.chatId} taskId={view.source} />
        </Suspense>
      ) : view.kind === "subagentTranscript" ? (
        <Suspense fallback={<p role="status">Loading subagent view…</p>}>
          <SubagentPaneView view={view} />
        </Suspense>
      ) : (
        <p role="status">Not available for this harness yet.</p>
      )}
    </section>
  );
}
