import { useMemo, type ReactNode, type RefObject } from "react";
import { useStore } from "zustand";
import {
  Bot,
  FileDiff,
  FileText,
  Folder,
  GitBranch,
  Globe2,
} from "../ui/leanIcons";
import { Workflow } from "../ui/leanIconNodesLazy";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { openAgentArtifact } from "../app/openAgentArtifact";
import { useWorkbenchStore } from "../app/store";
import {
  useSubagentPaneStore,
  validFocusedSubagentPage,
} from "../app/subagentPaneStore";
import { MenuPopover } from "../ui/MenuPopover";
import { openAgentPaneView } from "./agentPaneViewOpen";
import { openPaneBrowser } from "./AgentArtifactPaneControls";
import { useChatArtifacts } from "./chatArtifactsStore";
import {
  AgentOverviewEntries,
  diffStatsNode,
  overviewHeading,
  overviewRowButton,
  type OverviewRenderContext,
} from "./AgentPaneLauncher";
import { OverviewProgressSection } from "./OverviewProgressSection";
import { projectTaskProgress, type TaskChange } from "./taskResourceProjection";

export { AgentPaneLauncher } from "./AgentPaneLauncher";
export { AgentPaneAskPill } from "./AgentPaneAskPill";
export { AgentPaneViewCanvas } from "./AgentPaneViewCanvas";
export { PlanSummaryChip } from "./OverviewProgressSection";

const MAX_INLINE_CHANGES = 8;

export function AgentResourcesPopover({
  chatId,
  resourcesId,
  resourcesTriggerRef,
  showAllSources,
  onToggleSources,
  onDismiss,
}: {
  chatId: string;
  resourcesId: string;
  resourcesTriggerRef: RefObject<HTMLButtonElement | null>;
  showAllSources: boolean;
  onToggleSources: () => void;
  onDismiss: () => void;
}) {
  const chatArtifacts = useChatArtifacts(chatId);
  const project = useWorkbenchStore((state) => state.project);
  const generation = useWorkbenchStore((state) => state.projectGeneration);
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const page = useStore(acpProjectionStoreFor(chatId), (state) => state.page);
  const scope = useStore(acpProjectionStoreFor(chatId), (state) => state.scope);
  const validPage = validFocusedSubagentPage(
    page,
    scope,
    project?.id ?? null,
    chatId,
    generation,
    transitioning,
  );
  const progress = useMemo(
    () => projectTaskProgress(validPage ? page : null, chatId),
    [chatId, page, validPage],
  );
  const clearSubagent = () => useSubagentPaneStore.getState().select(false);
  const openItem = (
    item: TaskChange,
    target: "file" | "diff" | "workingTreeDiff",
    finish: (run: () => void) => void,
  ) =>
    void openAgentArtifact({
      owner: item.owner,
      target,
      resource: item.resource,
      ...(item.diffRef ? { diffRef: item.diffRef } : {}),
    }).then((opened) => {
      if (opened) {
        clearSubagent();
        finish(() => {});
      }
    });

  const renderSections = ({
    page: renderPage,
    validPage: renderValidPage,
    projected: { changes, outputs, prs, sources, sessionContext },
    finish,
    launch,
  }: OverviewRenderContext): [ReactNode, ReactNode] => {
    const visibleChanges = changes.slice(0, MAX_INLINE_CHANGES);
    const isStale = (item: TaskChange) =>
      !renderValidPage || item.owner.sessionId !== renderPage?.currentSessionId;
    const itemKey = (item: TaskChange) =>
      `${item.resource.rootId}:${item.label}`;
    const harnessName = sessionContext.bindingId
      ? (harnesses.find((entry) => entry.bindingId === sessionContext.bindingId)
          ?.name ?? sessionContext.bindingId)
      : null;
    const harnessModelLabel = [harnessName, sessionContext.modelId]
      .filter(Boolean)
      .join(" · ");
    const workspaceLabel = project?.name || project?.roots[0]?.name || "";
    const hasSessionContext = Boolean(
      harnessModelLabel || workspaceLabel || sessionContext.tools.length > 0,
    );
    return [
      <>
        {chatArtifacts.length > 0 ? (
          <section aria-label="Artifacts">
            {overviewHeading("Artifacts", chatArtifacts.length)}
            {chatArtifacts.map((artifact) => {
              const Icon =
                artifact.kind === "diagram"
                  ? Workflow
                  : artifact.kind === "html"
                    ? Globe2
                    : FileText;
              const detail =
                artifact.unresolvedAnnotationCount > 0
                  ? `v${artifact.version} · ${artifact.unresolvedAnnotationCount} open`
                  : `v${artifact.version}`;
              return overviewRowButton(
                artifact.title,
                <Icon size={15} aria-hidden="true" />,
                () =>
                  finish(() => {
                    clearSubagent();
                    openAgentPaneView(
                      {
                        chatId,
                        kind: "artifact",
                        title: artifact.title,
                        source: artifact.id,
                      },
                      artifact.id,
                    );
                  }),
                {
                  key: artifact.id,
                  ariaLabel: `Open artifact ${artifact.title}`,
                  title: artifact.summary || artifact.title,
                  detail,
                },
              );
            })}
          </section>
        ) : null}
        {visibleChanges.length > 0 ? (
          <section aria-label="Changed files">
            {overviewHeading("Changed files", changes.length)}
            {visibleChanges.map((change) =>
              overviewRowButton(
                change.label,
                <FileDiff size={15} aria-hidden="true" />,
                () =>
                  openItem(
                    change,
                    change.diffRef ? "diff" : "workingTreeDiff",
                    finish,
                  ),
                {
                  key: itemKey(change),
                  cls: "agent-overview__change",
                  ariaLabel: `Diff ${change.label}`,
                  disabled: isStale(change),
                  title: change.label,
                  detail: diffStatsNode(change.additions, change.deletions),
                },
              ),
            )}
            {changes.length > MAX_INLINE_CHANGES ? (
              <button
                className="agent-task-header__view-all"
                type="button"
                onClick={() => finish(() => launch("changes", chatId))}
              >
                {`View all ${changes.length} changes`}
              </button>
            ) : null}
          </section>
        ) : null}
        {outputs.length > 0 ? (
          <section aria-label="Outputs">
            {overviewHeading("Outputs")}
            {outputs.map((output) => {
              const stale = isStale(output);
              return overviewRowButton(
                output.label,
                <FileText size={16} aria-hidden="true" />,
                () => openItem(output, output.target, finish),
                {
                  key: itemKey(output),
                  ariaLabel: `Open output ${output.label}`,
                  disabled: stale,
                  title: stale
                    ? "This output belongs to an earlier session and cannot be opened here."
                    : output.label,
                },
              );
            })}
          </section>
        ) : null}
      </>,
      <>
        {prs.length > 0 ? (
          <section aria-label="Pull requests">
            {overviewHeading("Pull requests")}
            {prs.map((pr) =>
              overviewRowButton(
                pr.label,
                <GitBranch size={15} aria-hidden="true" />,
                () => finish(() => openPaneBrowser(pr.url, chatId)),
                {
                  key: pr.url,
                  ariaLabel: `Open PR ${pr.label}`,
                  title: pr.url,
                },
              ),
            )}
          </section>
        ) : null}
        {sources.length > 0 ? (
          <section aria-label="Sources">
            {overviewHeading("Sources")}
            {(showAllSources ? sources : sources.slice(-3)).map(
              (source, index) => (
                <span
                  key={source.label + ":" + index}
                  className="agent-overview__row"
                  title={
                    source.label + " - Recorded source; not a live browser link"
                  }
                >
                  <Globe2 size={16} aria-hidden="true" />
                  <span>{source.label}</span>
                </span>
              ),
            )}
            {sources.length > 3 ? (
              <button
                className="agent-task-header__view-all"
                type="button"
                onClick={onToggleSources}
              >
                {showAllSources ? "Show less" : "View all"}
              </button>
            ) : null}
          </section>
        ) : null}
        {hasSessionContext ? (
          <section
            aria-label="Used in this session"
            className="overview-session"
          >
            {overviewHeading("Used in this session")}
            {harnessModelLabel ? (
              <span className="agent-overview__row" title={harnessModelLabel}>
                <Bot size={15} aria-hidden="true" />
                <span>{harnessModelLabel}</span>
              </span>
            ) : null}
            {workspaceLabel ? (
              <span className="agent-overview__row" title={workspaceLabel}>
                <Folder size={15} aria-hidden="true" />
                <span>{workspaceLabel}</span>
              </span>
            ) : null}
            {sessionContext.tools.length > 0 ? (
              <div
                className="overview-session__chips"
                aria-label="Tools used in this session"
              >
                {sessionContext.tools.map((tool) => (
                  <span key={tool} className="overview-session__chip">
                    {tool}
                  </span>
                ))}
              </div>
            ) : null}
          </section>
        ) : null}
      </>,
    ];
  };

  return (
    <MenuPopover
      id={resourcesId}
      className="agent-task-header__resource-panel agent-overview"
      role="dialog"
      ariaLabel="Overview"
      open
      triggerRef={resourcesTriggerRef}
      onDismiss={onDismiss}
    >
      {overviewHeading("Overview")}
      <OverviewProgressSection
        chatId={chatId}
        progress={progress}
        onDone={onDismiss}
      />
      <AgentOverviewEntries
        chatId={chatId}
        onDone={onDismiss}
        focusReturn={resourcesTriggerRef}
        renderSections={renderSections}
      />
    </MenuPopover>
  );
}
