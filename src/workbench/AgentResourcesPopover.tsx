import type { RefObject } from "react";
import { FileDiff, FileText, GitBranch, Globe2 } from "../ui/leanIcons";
import { Workflow } from "../ui/leanIconNodesLazy";
import { openAgentArtifact } from "../app/openAgentArtifact";
import { useSubagentPaneStore } from "../app/subagentPaneStore";
import { MenuPopover } from "../ui/MenuPopover";
import { openAgentPaneView } from "./agentPaneViewOpen";
import { openPaneBrowser } from "./AgentArtifactPaneControls";
import { useChatArtifacts } from "./chatArtifactsStore";
import {
  AgentOverviewEntries,
  countBadge,
  overviewRowButton,
  type OverviewRenderContext,
} from "./AgentPaneLauncher";
import type { TaskChange } from "./taskResourceProjection";
import "./agent-resources.css";

export { AgentPaneLauncher, AgentPaneAskPill } from "./AgentPaneLauncher";
export { AgentPaneViewCanvas } from "./AgentPaneViewCanvas";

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
        useSubagentPaneStore.getState().select(false);
        finish(() => {});
      }
    });

  const renderBody = ({
    page,
    validPage,
    projected: { changes, outputs },
    finish,
    launch,
  }: OverviewRenderContext) => {
    const visibleChanges = changes.slice(0, MAX_INLINE_CHANGES);
    return (
      <>
        {chatArtifacts.length > 0 ? (
          <section aria-label="Artifacts">
            <strong className="agent-overview__heading">
              Artifacts{countBadge(chatArtifacts.length)}
            </strong>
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
                    useSubagentPaneStore.getState().select(false);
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
            <strong className="agent-overview__heading">
              Changed files{countBadge(changes.length)}
            </strong>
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
                  key: `${change.resource.rootId}:${change.label}`,
                  cls: "agent-overview__change",
                  ariaLabel: `Diff ${change.label}`,
                  disabled:
                    !validPage ||
                    change.owner.sessionId !== page?.currentSessionId,
                  title: change.label,
                  detail:
                    change.additions !== null || change.deletions !== null ? (
                      <span className="agent-overview__diff-stats">
                        {change.additions !== null
                          ? `+${change.additions}`
                          : ""}
                        {change.additions !== null && change.deletions !== null
                          ? " "
                          : ""}
                        {change.deletions !== null
                          ? `-${change.deletions}`
                          : ""}
                      </span>
                    ) : null,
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
            <strong className="agent-overview__heading">Outputs</strong>
            {outputs.map((output) => {
              const stale =
                !validPage || output.owner.sessionId !== page?.currentSessionId;
              return overviewRowButton(
                output.label,
                <FileText size={16} aria-hidden="true" />,
                () => openItem(output, output.target, finish),
                {
                  key: `${output.resource.rootId}:${output.label}`,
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
      </>
    );
  };

  const renderFooter = ({
    projected: { prs, sources },
    finish,
  }: OverviewRenderContext) => (
    <>
      {prs.length > 0 ? (
        <section aria-label="Pull requests">
          <strong className="agent-overview__heading">Pull requests</strong>
          {prs.map((pr) =>
            overviewRowButton(
              pr.label,
              <GitBranch size={15} aria-hidden="true" />,
              () => finish(() => openPaneBrowser(pr.url)),
              { key: pr.url, ariaLabel: `Open PR ${pr.label}`, title: pr.url },
            ),
          )}
        </section>
      ) : null}
      {sources.length > 0 ? (
        <section aria-label="Sources">
          <strong className="agent-overview__heading">Sources</strong>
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
    </>
  );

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
      <strong className="agent-overview__heading">Overview</strong>
      <AgentOverviewEntries
        chatId={chatId}
        onDone={onDismiss}
        focusReturn={resourcesTriggerRef}
        renderBody={renderBody}
        renderFooter={renderFooter}
      />
    </MenuPopover>
  );
}
