import { useHarnesses } from "../../app/workbenchReads";
import {
  useEffect,
  useMemo,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { FileText, Folder, Globe2 } from "../../ui/leanIcons";
import { PickerLogo } from "../../ui/PickerLogo";
import { formatModelDisplayName } from "../../domain/modelDisplayName";
import { MenuPopover } from "../../ui/MenuPopover";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { useChatArtifacts } from "../../shared/state/chatArtifactsStore";
import type { OverviewSectionPreferences } from "../../services/overviewPreferences";
import {
  AgentOverviewEntries,
  useOverviewPage,
  type OverviewRenderContext,
} from "../artifacts/AgentPaneLauncher";
import {
  ChatArtifactsSection,
  ChatChangesSection,
  CollapsibleOverviewSection,
  openTaskChangeItem,
  overviewRowButton,
  sessionBelongsToChat,
} from "./ChatOverviewSections";
import { OverviewProgressSection } from "./OverviewProgressSection";
import { projectTaskProgress } from "./taskResourceProjection";
import type * as OverviewExtChunk from "./OverviewQuickNav";

type OverviewExtComponents = Omit<
  typeof OverviewExtChunk,
  "subscribeOverviewPanel"
>;
const loadOverviewExt = () => import("./OverviewQuickNav");
const OverviewExtPart = lazyParts<OverviewExtComponents>(
  loadOverviewExt as () => Promise<OverviewExtComponents>,
);
const noopDismiss = () => {};

export { AgentPaneLauncher } from "../artifacts/AgentPaneLauncher";
export { AgentPaneAskPill } from "../artifacts/AgentPaneAskPill";
export { AgentPaneViewCanvas } from "../artifacts/AgentPaneViewCanvas";
export { PlanSummaryChip } from "./OverviewProgressSection";

export function AgentResourcesPopover({
  chatId,
  resourcesId,
  resourcesTriggerRef,
  showAllSources,
  onToggleSources,
  onDismiss,
  docked = false,
}: {
  chatId: string;
  resourcesId: string;
  resourcesTriggerRef: RefObject<HTMLButtonElement | null>;
  showAllSources: boolean;
  onToggleSources: () => void;
  onDismiss: () => void;
  docked?: boolean;
}) {
  const chatArtifacts = useChatArtifacts(chatId);
  const harnesses = useHarnesses();
  const [prefs, setPrefs] = useState<OverviewSectionPreferences | null>(null);
  const [isDocked, setIsDocked] = useState(false);
  useEffect(() => {
    let live = true;
    let dispose: (() => void) | undefined;
    void loadOverviewExt()
      .then(({ subscribeOverviewPanel }) => {
        if (live) {
          dispose = subscribeOverviewPanel(
            chatId,
            docked,
            setPrefs,
            setIsDocked,
          );
        }
      })
      .catch(() => undefined);
    return () => {
      live = false;
      dispose?.();
    };
  }, [chatId, docked]);
  const { page, validPage, project } = useOverviewPage(chatId);
  const progress = useMemo(
    () => projectTaskProgress(validPage ? page : null, chatId),
    [chatId, page, validPage],
  );

  const renderSections = ({
    page: renderPage,
    validPage: renderValidPage,
    projected: {
      changes,
      changesCount,
      outputs,
      prs,
      sources,
      sessionContext: sc,
    },
    finish,
    launch,
  }: OverviewRenderContext): [ReactNode, ReactNode] => {
    const section = (
      label: string,
      body: ReactNode,
      className?: string,
      count?: number,
    ) => (
      <CollapsibleOverviewSection
        label={label}
        count={count}
        className={className}
      >
        {body}
      </CollapsibleOverviewSection>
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
    const hasAny = Boolean(
      ws ||
      sc.harnesses[0] ||
      sc.tools[0] ||
      changes[0] ||
      chatArtifacts[0] ||
      outputs[0] ||
      prs[0] ||
      sources[0] ||
      progress.totalCount,
    );
    const rp = renderValidPage ? renderPage : null;
    return [
      <>
        <OverviewExtPart
          part="OverviewQuickNav"
          chatId={chatId}
          page={rp}
          changes={changes}
          changesCount={changesCount}
          launch={launch}
          finish={finish}
        />
        {prefs?.goals !== false ? (
          <OverviewExtPart
            part="OverviewGoalsSection"
            chatId={chatId}
            page={rp}
          />
        ) : null}
        {!renderValidPage && !hasAny ? (
          <p className="agent-overview__empty">
            Start a prompt to see session details.
          </p>
        ) : null}
        {prefs?.sessionDetails !== false &&
        (sc.harnesses[0] || ws || sc.tools[0])
          ? section(
              "Session",
              <>
                {sc.harnesses.map((e) => {
                  const h = harnesses.find((x) => x.bindingId === e.bindingId);
                  const n = h?.name ?? e.bindingId;
                  const model = e.modelId
                    ? formatModelDisplayName(e.modelId)
                    : null;
                  return row(
                    `${e.bindingId}:${e.modelId ?? ""}`,
                    <PickerLogo icon={h?.brand ?? "generic"} />,
                    model ? `${n} · ${model}` : n,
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
                    {sc.tools.slice(0, 12).map((tool) => (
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
        {prefs?.changedFiles !== false ? (
          <ChatChangesSection
            changes={changes}
            totalCount={changesCount}
            validPage={renderValidPage}
            page={renderPage}
            finish={finish}
            maxInline={6}
            onViewAll={() => finish(() => launch("changes", chatId))}
          />
        ) : null}
        {prefs?.artifacts !== false ? (
          <ChatArtifactsSection
            chatId={chatId}
            artifacts={chatArtifacts}
            onSelect={finish}
          />
        ) : null}
        {prefs?.outputs !== false && outputs[0]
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
              undefined,
              outputs.length,
            )
          : null}
      </>,
      <>
        {prefs?.pullRequests !== false && prs[0] ? (
          <OverviewExtPart
            part="OverviewPullRequestsSection"
            chatId={chatId}
            prs={prs}
            finish={finish}
          />
        ) : null}
        {prefs?.sources !== false && sources[0]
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
              undefined,
              sources.length,
            )
          : null}
      </>,
    ];
  };

  const done = isDocked ? noopDismiss : onDismiss;
  const content = (
    <>
      <OverviewExtPart
        part="OverviewHeader"
        chatId={chatId}
        preferences={prefs}
        docked={isDocked}
        onDismiss={onDismiss}
      />
      {prefs?.progress !== false ? (
        <OverviewProgressSection
          chatId={chatId}
          progress={progress}
          onDone={done}
        />
      ) : null}
      <AgentOverviewEntries
        chatId={chatId}
        onDone={done}
        focusReturn={isDocked ? undefined : resourcesTriggerRef}
        sectionVisibility={{
          subagents: prefs?.subagents !== false,
          backgroundTasks: prefs?.backgroundTasks !== false,
        }}
        backgroundTasksSlot={
          <OverviewExtPart
            part="OverviewBackgroundTasks"
            chatId={chatId}
            page={validPage ? page : null}
          />
        }
        renderSections={renderSections}
      />
    </>
  );

  const panelClass = "agent-task-header__resource-panel agent-overview";
  if (isDocked) {
    return (
      <aside
        id={resourcesId}
        className={`${panelClass} agent-overview--docked`}
        aria-label="Overview"
      >
        {content}
      </aside>
    );
  }

  return (
    <MenuPopover
      id={resourcesId}
      className={panelClass}
      role="dialog"
      ariaLabel="Overview"
      open
      triggerRef={resourcesTriggerRef}
      onDismiss={onDismiss}
    >
      {content}
    </MenuPopover>
  );
}
