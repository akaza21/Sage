import { useMemo, type ReactNode, type RefObject } from "react";
import { FileText, Folder, GitBranch, Globe2 } from "../ui/leanIcons";
import { PickerLogo } from "../ui/PickerLogo";
import { useWorkbenchStore } from "../app/store";
import { MenuPopover } from "../ui/MenuPopover";
import { openPaneBrowser } from "./openPaneBrowser";
import { useChatArtifacts } from "./chatArtifactsStore";
import {
  AgentOverviewEntries,
  useOverviewPage,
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
import { OverviewProgressSection } from "./OverviewProgressSection";
import { projectTaskProgress } from "./taskResourceProjection";

export { AgentPaneLauncher } from "./AgentPaneLauncher";
export { AgentPaneAskPill } from "./AgentPaneAskPill";
export { AgentPaneViewCanvas } from "./AgentPaneViewCanvas";
export { PlanSummaryChip } from "./OverviewProgressSection";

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
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const { page, validPage, project } = useOverviewPage(chatId);
  const progress = useMemo(
    () => projectTaskProgress(validPage ? page : null, chatId),
    [chatId, page, validPage],
  );

  const renderSections = ({
    page: renderPage,
    validPage: renderValidPage,
    projected: { changes, outputs, prs, sources, sessionContext: sc },
    finish,
    launch,
  }: OverviewRenderContext): [ReactNode, ReactNode] => {
    const section = (label: string, body: ReactNode, className?: string) => (
      <section aria-label={label} className={className}>
        {overviewHeading(label)}
        {body}
      </section>
    );
    const ws = project?.name || project?.roots[0]?.name;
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
          maxInline={8}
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
        {sc.harnesses[0] || ws || sc.tools[0]
          ? section(
              "Used in this session",
              <>
                {sc.harnesses.map((e) => {
                  const h = harnesses.find((x) => x.bindingId === e.bindingId);
                  const n = h?.name ?? e.bindingId;
                  return row(
                    `${e.bindingId}:${e.modelId ?? ""}`,
                    <PickerLogo icon={h?.brand ?? "generic"} />,
                    e.modelId ? `${n} · ${e.modelId}` : n,
                  );
                })}
                {ws
                  ? row(
                      "workspace",
                      <Folder size={15} aria-hidden="true" />,
                      ws,
                    )
                  : null}
                {sc.tools[0] ? (
                  <div
                    className="overview-session__chips"
                    aria-label="Tools used in this session"
                  >
                    {sc.tools.map((tool) => (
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
      <AgentOverviewEntries
        chatId={chatId}
        onDone={onDismiss}
        focusReturn={resourcesTriggerRef}
        renderSections={renderSections}
      />
    </MenuPopover>
  );
}
