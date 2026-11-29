import { lazy, Suspense } from "react";
import { useWorkbenchStore } from "../app/store";
import { MermaidFigureBoundary } from "../features/chat/acp/MermaidFigureBoundary";
import type { AgentPaneView } from "./agentPaneViews";

const ArtifactSurface = lazy(() =>
  import("../features/artifacts/ArtifactSurface").then((module) => ({
    default: module.ArtifactSurface,
  })),
);

const ArtifactsListView = lazy(() =>
  import("../features/artifacts/ArtifactSurface").then((module) => ({
    default: module.ArtifactsListView,
  })),
);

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
 * A diagram opens at full pane width; an artifact, a subagent's transcript,
 * and a background task's output load lazily into the right pane.
 */
export function AgentPaneViewCanvas({
  view,
  maximized = false,
  onToggleFullView,
  onRestorePane,
}: {
  view: AgentPaneView;
  maximized?: boolean;
  onToggleFullView?: () => void;
  onRestorePane?: () => void;
}) {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  return (
    <section
      className={`agent-pane-view agent-pane-view--${view.kind}`}
      aria-label={view.title}
    >
      {view.kind === "artifact" && view.source && projectId ? (
        <Suspense fallback={<p role="status">Loading artifact…</p>}>
          <ArtifactSurface
            projectId={projectId}
            chatId={view.chatId}
            artifactId={view.source}
            maximized={maximized}
            onToggleFullView={onToggleFullView}
            onRestorePane={onRestorePane}
          />
        </Suspense>
      ) : view.kind === "artifactsList" ? (
        <Suspense fallback={<p role="status">Loading artifacts…</p>}>
          <ArtifactsListView projectId={projectId} chatId={view.chatId} />
        </Suspense>
      ) : view.kind === "diagram" && view.source !== undefined ? (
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
