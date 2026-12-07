import type {
  ArtifactKind,
  ArtifactSummary,
} from "../../features/artifacts/types";
import { Bot, FileText, Globe2, TerminalSquare, X } from "../../ui/leanIcons";
import { Workflow } from "../../ui/leanIconNodesLazy";
import {
  closeAgentPaneView,
  selectAgentPaneView,
  type AgentPaneView,
} from "../../shared/state/agentPaneViews";

function paneViewArtifactMeta(
  view: AgentPaneView,
  chatArtifacts: readonly ArtifactSummary[],
): { artifactKind?: ArtifactKind; badge: string | null } {
  const s =
    view.kind === "artifact" && view.source
      ? chatArtifacts.find((item) => item.id === view.source)
      : undefined;
  return s
    ? {
        artifactKind: s.kind,
        badge:
          `v${s.version}` +
          (s.unresolvedAnnotationCount
            ? ` · ${s.unresolvedAnnotationCount}`
            : ""),
      }
    : { badge: null };
}

const VIEW_ICON = {
  artifact: FileText,
  artifactsList: FileText,
  diagram: Workflow,
  subagentTranscript: Bot,
  backgroundTask: TerminalSquare,
} as const;

export function AgentPaneViewTabs({
  views,
  selectedViewId,
  chatArtifacts,
  tabClass,
}: {
  views: readonly AgentPaneView[];
  selectedViewId: string | null;
  chatArtifacts: readonly ArtifactSummary[];
  tabClass: (selected: boolean) => string;
}) {
  return views.map((view) => {
    const { artifactKind, badge } = paneViewArtifactMeta(view, chatArtifacts);
    const Icon = artifactKind
      ? artifactKind === "diagram"
        ? Workflow
        : artifactKind === "html"
          ? Globe2
          : FileText
      : VIEW_ICON[view.kind];
    const selected = view.id === selectedViewId;
    return (
      <div
        className={tabClass(selected)}
        key={view.id}
        role="presentation"
        data-resource-kind={view.kind}
      >
        <button
          className="tab__activate"
          type="button"
          role="tab"
          aria-selected={selected}
          title={badge ? `${view.title} (${badge})` : view.title}
          onClick={() => selectAgentPaneView(view.id)}
        >
          <Icon size={16} strokeWidth={1.8} aria-hidden="true" />
          <span className="tab__path">
            <span className="tab__basename">{view.title}</span>
          </span>
          {badge ? (
            <span className="agent-artifact-tab__new">{badge}</span>
          ) : null}
        </button>
        <button
          className="tab__close"
          type="button"
          aria-label={`Close ${view.title}`}
          onClick={() => closeAgentPaneView(view.id)}
        >
          <X size={14} aria-hidden="true" />
        </button>
      </div>
    );
  });
}
