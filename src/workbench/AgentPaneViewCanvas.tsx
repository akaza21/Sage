import { lazy, Suspense } from "react";
import { useStore } from "zustand";
import { MermaidFigureBoundary } from "../features/chat/acp/MermaidFigureBoundary";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import { BackgroundTaskOutput } from "./BackgroundTaskOutput";
import { subagentViewTarget, type AgentPaneView } from "./agentPaneViews";

const SubagentSurface = lazy(() =>
  import("./SubagentSurface").then((module) => ({
    default: module.SubagentSurface,
  })),
);

/** A subagent's transcript: read where the harness offers it, else its summary. */
function SubagentTranscript({ view }: { view: AgentPaneView }) {
  const page = useStore(
    acpProjectionStoreFor(view.chatId),
    (state) => state.page,
  );
  const generation = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const target = subagentViewTarget(view);
  return page && target ? (
    <Suspense fallback={<p role="status">Loading subagent view…</p>}>
      <SubagentSurface
        page={page}
        projectGeneration={String(generation)}
        itemId={target.itemId}
        agentKey={target.agentKey}
      />
    </Suspense>
  ) : (
    <p role="status">This subagent is no longer in the chat.</p>
  );
}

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
        <BackgroundTaskOutput chatId={view.chatId} taskId={view.source} />
      ) : view.kind === "subagentTranscript" ? (
        <SubagentTranscript view={view} />
      ) : (
        <p role="status">Not available for this harness yet.</p>
      )}
    </section>
  );
}
