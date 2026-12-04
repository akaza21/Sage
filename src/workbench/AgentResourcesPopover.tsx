import { useMemo, type ReactNode, type RefObject } from "react";
import { useStore } from "zustand";
import { Bot, FileText, Folder, GitBranch, Globe2 } from "../ui/leanIcons";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import { validFocusedSubagentPage } from "../app/subagentPaneStore";
import { MenuPopover } from "../ui/MenuPopover";
import { openPaneBrowser } from "./openPaneBrowser";
import { useChatArtifacts } from "./chatArtifactsStore";
import {
  AgentOverviewEntries,
  type OverviewRenderContext,
} from "./AgentPaneLauncher";
import {
  ChatArtifactsSection,
  ChatChangesSection,
  openTaskChangeItem,
  overviewHeading,
  overviewRowButton,
  sessionBelongsToChat,
} from "./ChatOverviewSections";
import { lazyParts } from "../features/chat/lazyParts";
import type * as DelegatedChunk from "./DelegatedSubthreads";
import { OverviewProgressSection } from "./OverviewProgressSection";
import { projectTaskProgress } from "./taskResourceProjection";

const DelegatedPart = lazyParts<
  Pick<typeof DelegatedChunk, "OverviewSubthreadsSection">
>(() => import("./DelegatedSubthreads"));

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

  const renderSections = ({
    page: renderPage,
    validPage: renderValidPage,
    projected: { changes, outputs, prs, sources, sessionContext },
    finish,
    launch,
  }: OverviewRenderContext): [ReactNode, ReactNode] => {
    const section = (label: string, body: ReactNode, className?: string) => (
      <section aria-label={label} className={className}>
        {overviewHeading(label)}
        {body}
      </section>
    );
    const harnessLabels = sessionContext.harnesses.map((entry) =>
      [
        harnesses.find((h) => h.bindingId === entry.bindingId)?.name ??
          entry.bindingId,
        entry.modelId,
      ]
        .filter(Boolean)
        .join(" · "),
    );
    const workspaceLabel = project?.name || project?.roots[0]?.name;
    const row = (
      key: string,
      icon: ReactNode,
      label: string,
      title = label,
    ) => (
      <span key={key} className="agent-overview__row" title={title}>
        {icon}
        <span>{label}</span>
      </span>
    );
    return [
      <>
        <ChatArtifactsSection
          chatId={chatId}
          artifacts={chatArtifacts}
          onSelect={finish}
        />
        <ChatChangesSection
          changes={changes}
          validPage={renderValidPage}
          page={renderPage}
          finish={finish}
          maxInline={MAX_INLINE_CHANGES}
          onViewAll={() => finish(() => launch("changes", chatId))}
        />
        {outputs[0]
          ? section(
              "Outputs",
              outputs.map((output) => {
                const stale =
                  !renderValidPage ||
                  !sessionBelongsToChat(renderPage, output.owner.sessionId);
                return overviewRowButton(
                  output.label,
                  <FileText size={16} aria-hidden="true" />,
                  () => openTaskChangeItem(output, output.target, finish),
                  {
                    key: `${output.resource.rootId}:${output.label}`,
                    ariaLabel: `Open output ${output.label}`,
                    disabled: stale,
                    title: stale
                      ? "This output belongs to an earlier session and cannot be opened here."
                      : output.label,
                  },
                );
              }),
            )
          : null}
      </>,
      <>
        {prs[0]
          ? section(
              "Pull requests",
              prs.map((pr) =>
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
              ),
            )
          : null}
        {sources[0]
          ? section(
              "Sources",
              <>
                {(showAllSources ? sources : sources.slice(-3)).map(
                  (source, index) =>
                    row(
                      `${source.label}:${index}`,
                      <Globe2 size={16} aria-hidden="true" />,
                      source.label,
                      `${source.label} - Recorded source; not a live browser link`,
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
              </>,
            )
          : null}
        {harnessLabels[0] || workspaceLabel || sessionContext.tools[0]
          ? section(
              "Used in this session",
              <>
                {harnessLabels.map((label) =>
                  row(label, <Bot size={15} aria-hidden="true" />, label),
                )}
                {workspaceLabel
                  ? row(
                      "workspace",
                      <Folder size={15} aria-hidden="true" />,
                      workspaceLabel,
                    )
                  : null}
                {sessionContext.tools[0] ? (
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
              </>,
              "overview-session",
            )
          : null}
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
      {project?.id ? (
        <DelegatedPart
          part="OverviewSubthreadsSection"
          projectId={project.id}
          parentChatId={chatId}
          onDone={onDismiss}
        />
      ) : null}
      <AgentOverviewEntries
        chatId={chatId}
        onDone={onDismiss}
        focusReturn={resourcesTriggerRef}
        renderSections={renderSections}
      />
    </MenuPopover>
  );
}
