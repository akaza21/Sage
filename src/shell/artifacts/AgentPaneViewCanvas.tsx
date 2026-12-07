import { useWorkbenchStore } from "../../app/store";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { MermaidFigureBoundary } from "../../features/chat/acp/turns/MermaidFigureBoundary";
import type { AgentPaneView } from "../../shared/state/agentPaneViews";

/** The one dynamic entry for the lazy SubagentSurface chunk. */
export const loadSubagentSurface = () => import("../agent/SubagentSurface");

const ArtifactPart = lazyParts(
  () => import("../../features/artifacts/ArtifactSurface"),
);
const BgTaskPart = lazyParts(() =>
  import("../agent/BackgroundTaskOutput").then(({ BackgroundTaskOutput }) => ({
    BackgroundTaskOutput,
  })),
);
const SubagentPart = lazyParts(loadSubagentSurface);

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
        <ArtifactPart
          part="ArtifactSurface"
          projectId={projectId}
          chatId={view.chatId}
          artifactId={view.source}
          maximized={maximized}
          onToggleFullView={onToggleFullView}
          onRestorePane={onRestorePane}
        />
      ) : view.kind === "artifactsList" ? (
        <ArtifactPart
          part="ArtifactsListView"
          projectId={projectId}
          chatId={view.chatId}
        />
      ) : view.kind === "diagram" && view.source !== undefined ? (
        <MermaidFigureBoundary source={view.source} />
      ) : view.kind === "backgroundTask" && view.source ? (
        <BgTaskPart
          part="BackgroundTaskOutput"
          chatId={view.chatId}
          taskId={view.source}
        />
      ) : view.kind === "subagentTranscript" ? (
        <SubagentPart part="SubagentPaneView" view={view} />
      ) : (
        <p role="status">Not available for this harness yet.</p>
      )}
    </section>
  );
}
