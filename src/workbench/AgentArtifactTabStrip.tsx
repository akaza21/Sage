import { Eye, GitCompareArrows, Globe2, X } from "../ui/leanIcons";
import { Pin } from "../ui/leanIconNodesLazy";
import { useChatArtifacts } from "./chatArtifactsStore";
import { AgentPaneViewTabs } from "./AgentPaneViewTabs";

import {
  useSubagentPaneStore,
  type SubagentPaneTab,
  type SubagentPaneTarget,
} from "../app/subagentPaneStore";
import { useRef, type ReactNode } from "react";
import { lazyParts } from "../features/chat/lazyParts";
import { useResourceTabStrip } from "./useResourceTabStrip";

const BrowserPinPart = lazyParts(() => import("./pinnedAppsLazy"));

import {
  agentArtifactPendingTargets,
  sameAgentArtifactTarget,
  type AgentArtifactFollowRecord,
  type AgentArtifactTarget,
  useAgentArtifactFollowStore,
} from "../app/agentArtifactFollowStore";
import type { AcpChatPage } from "../domain/acpProjection";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import type { WorkbenchTab } from "../domain/workbench";
import { FileKindIcon } from "../features/files/FileKindIcon";
import { BrowserFavicon } from "../features/browser/browserFavicon";
import { SAGE_BROWSER_TAB_DRAG_MIME } from "../domain/pinnedBrowserApp";
import { artifactChipStatsForTab } from "./artifactChipStats";
import { artifactTabParts } from "./agentArtifactTabPresentation";
import { useAgentChangesState } from "./agentChangesState";
import { selectAgentPaneView, type AgentPaneView } from "./agentPaneViews";
import "./AgentArtifactPaneTabs.css";

type AgentArtifactTabStripProps = {
  artifacts: readonly WorkbenchTab[];
  selectedTarget: AgentArtifactTarget | null;
  focusedOwner: AgentArtifactOwner | null;
  focusedPage: AcpChatPage | null;
  previewSelected: boolean;
  previewOpen: boolean;
  subagentTabs: readonly SubagentPaneTab[];
  selectedSubagentKey: string | null;
  subagentSelected: boolean;
  onSelectSubagentTab: (target: SubagentPaneTarget) => void;
  onCloseSubagentTab: (target: SubagentPaneTarget) => void;
  record: AgentArtifactFollowRecord | null;
  availableTargets: readonly AgentArtifactTarget[];
  activateTab: (tabId: string) => Promise<void> | void;
  closeTab: (tabId: string) => void;
  changesTab?: ReactNode;
  views?: readonly AgentPaneView[];
  selectedViewId?: string | null;
};

export function AgentArtifactTabStrip({
  artifacts,
  selectedTarget,
  focusedOwner,
  focusedPage,
  previewSelected,
  previewOpen,
  subagentTabs,
  selectedSubagentKey,
  subagentSelected,
  onSelectSubagentTab,
  onCloseSubagentTab,
  record,
  availableTargets,
  activateTab,
  closeTab,
  changesTab,
  views = [],
  selectedViewId = null,
}: AgentArtifactTabStripProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const onTabKeyDown = useResourceTabStrip(scrollRef);
  const chatArtifacts = useChatArtifacts(
    focusedOwner?.chatId ?? views[0]?.chatId,
  );
  const pendingTargets = agentArtifactPendingTargets(record);
  const latestPendingTarget = pendingTargets.at(-1) ?? null;
  const following = record?.mode !== "pinned";
  const previewPending = pendingTargets.some(
    (target) => target.kind === "preview",
  );
  const fileOrDiffPending = pendingTargets.some(
    (target) => target.kind === "tab",
  );
  const pendingLabel = pendingTargets.length > 0 ? "New" : null;
  const descriptionIdForTab = (index: number) =>
    `agent-artifact-pending-${index}`;
  const modeLabel = following ? "Following latest" : "Pinned";
  const followTitle = following
    ? "Following the newest resource from this chat"
    : latestPendingTarget
      ? "A newer resource arrived. Select to follow it."
      : "Pinned to this resource. Select to follow the newest resource.";
  const clearPane = () => {
    useAgentChangesState.getState().select(false);
    useSubagentPaneStore.getState().select(false);
    selectAgentPaneView(null);
  };
  const pendingMark = (pending: boolean, id: string) =>
    pending ? (
      <span
        id={id}
        className="agent-artifact-tab__new"
        title="New resource arrived while pinned"
      >
        <span className="sr-only">New resource</span>
      </span>
    ) : null;
  const tabClass = (selected: boolean, pending = false) =>
    `tab ${selected ? "tab--active" : ""}${pending ? " tab--pending" : ""}`;
  return (
    <>
      <nav className="tab-strip" aria-label="Agent artifact tabs">
        <div
          ref={scrollRef}
          className="tab-strip__scroll"
          role="tablist"
          aria-label="Resources"
          onKeyDown={onTabKeyDown}
        >
          {changesTab}
          {artifacts.map((tab, index) => {
            const selected =
              selectedTarget?.kind === "tab" && tab.id === selectedTarget.tabId;
            const stats = artifactChipStatsForTab(
              tab,
              focusedOwner ? focusedPage : null,
            );
            const [fullPath, basename, directory] = artifactTabParts(tab);
            const kindLabel =
              tab.kind === "file"
                ? "File"
                : tab.kind === "browser"
                  ? "Browser"
                  : "Diff";
            const accessibleName = `${kindLabel} ${fullPath}`;
            const pending = pendingTargets.some((target) =>
              sameAgentArtifactTarget(target, {
                kind: "tab",
                tabId: tab.id,
              }),
            );
            return (
              <div
                className={tabClass(selected, pending)}
                key={tab.id}
                role="presentation"
                data-resource-kind={tab.kind}
                draggable={tab.kind === "browser"}
                onDragStart={(event) => {
                  if (tab.kind !== "browser") return;
                  event.dataTransfer.effectAllowed = "copy";
                  event.dataTransfer.setData(
                    SAGE_BROWSER_TAB_DRAG_MIME,
                    JSON.stringify({
                      tabId: tab.id,
                      url: tab.browserUrl,
                      title: tab.title,
                    }),
                  );
                  event.dataTransfer.setData(
                    "text/plain",
                    tab.browserUrl ?? tab.title,
                  );
                }}
              >
                <button
                  className="tab__activate"
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  aria-label={accessibleName}
                  aria-describedby={
                    pending ? descriptionIdForTab(index) : undefined
                  }
                  data-resource-root-id={tab.resource?.rootId}
                  data-resource-relative-path={tab.resource?.relativePath}
                  title={accessibleName}
                  onClick={() => {
                    clearPane();
                    if (focusedOwner) {
                      useAgentArtifactFollowStore.getState().pin(focusedOwner, {
                        kind: "tab",
                        tabId: tab.id,
                      });
                    }
                    void activateTab(tab.id);
                  }}
                >
                  {tab.kind === "file" ? (
                    <FileKindIcon
                      path={tab.resource?.relativePath ?? tab.title}
                      size={16}
                    />
                  ) : tab.kind === "browser" ? (
                    <BrowserFavicon
                      key={tab.favicon ?? ""}
                      value={tab.favicon}
                      className="tab__favicon"
                      fallback={
                        <Globe2
                          size={16}
                          strokeWidth={1.8}
                          aria-hidden="true"
                        />
                      }
                    />
                  ) : (
                    <GitCompareArrows
                      size={16}
                      strokeWidth={1.8}
                      aria-hidden="true"
                    />
                  )}
                  <span className="tab__path" aria-hidden="true">
                    <span className="tab__dir">{directory}</span>
                    <span className="tab__basename">{basename}</span>
                  </span>
                  {tab.dirty === true ? (
                    <span className="tab__dirty" title="Unsaved changes" />
                  ) : null}
                  {stats?.additionsLabel ? (
                    <span className="tab__count tab__count--add">
                      {stats.additionsLabel}
                    </span>
                  ) : null}
                  {stats?.deletionsLabel ? (
                    <span className="tab__count tab__count--del">
                      {stats.deletionsLabel}
                    </span>
                  ) : null}
                  {pendingMark(pending, descriptionIdForTab(index))}
                </button>
                <button
                  className="tab__close"
                  type="button"
                  aria-label={`Close ${tab.title}`}
                  onClick={() => closeTab(tab.id)}
                >
                  <X size={14} aria-hidden="true" />
                </button>
              </div>
            );
          })}
          {focusedOwner !== null && previewOpen ? (
            <div
              className={tabClass(previewSelected, previewPending)}
              role="presentation"
              data-resource-kind="preview"
            >
              <button
                className="tab__activate"
                type="button"
                role="tab"
                aria-selected={previewSelected}
                aria-label="Preview"
                title="Preview"
                aria-describedby={
                  previewPending ? "preview-new-resource" : undefined
                }
                onClick={() => {
                  clearPane();
                  useAgentArtifactFollowStore
                    .getState()
                    .pin(focusedOwner, { kind: "preview" });
                }}
              >
                <Eye size={16} strokeWidth={1.8} aria-hidden="true" />
                <span className="tab__path" aria-hidden="true">
                  <span className="tab__basename">Preview</span>
                </span>
                {pendingMark(previewPending, "preview-new-resource")}
              </button>
            </div>
          ) : null}
          {subagentTabs.map((tab) => {
            const active = subagentSelected && selectedSubagentKey === tab.key;
            return (
              <div
                key={tab.key}
                className={tabClass(active)}
                role="presentation"
                data-resource-kind="subagent"
              >
                <button
                  className="tab__activate"
                  type="button"
                  role="tab"
                  aria-selected={active}
                  aria-label={tab.label}
                  title={tab.label}
                  onClick={() => onSelectSubagentTab(tab)}
                >
                  <span className="tab__person" aria-hidden="true" />
                  <span className="tab__path">
                    <span className="tab__basename">{tab.label}</span>
                  </span>
                </button>
                <button
                  className="tab__close"
                  type="button"
                  aria-label={`Close ${tab.label}`}
                  onClick={() => onCloseSubagentTab(tab)}
                >
                  <X size={14} aria-hidden="true" />
                </button>
              </div>
            );
          })}
          <AgentPaneViewTabs
            views={views}
            selectedViewId={selectedViewId}
            chatArtifacts={chatArtifacts}
            tabClass={tabClass}
          />
        </div>
      </nav>
      {selectedTarget?.kind === "tab"
        ? (() => {
            const active = artifacts.find(
              (tab) =>
                tab.id === selectedTarget.tabId && tab.kind === "browser",
            );
            return active ? (
              <BrowserPinPart
                part="BrowserPinControl"
                tabId={active.id}
                projectId={focusedOwner?.projectId ?? null}
                url={active.browserUrl ?? null}
                title={active.title}
                disabled={!active.browserUrl}
              />
            ) : null;
          })()
        : null}
      {focusedOwner && record && availableTargets.length > 1 ? (
        <button
          className={`agent-artifact-pane__follow agent-artifact-pane__follow--${record.mode}${
            latestPendingTarget ? " agent-artifact-pane__follow--pending" : ""
          }`}
          type="button"
          aria-label={
            following
              ? "Following latest resource"
              : previewPending && fileOrDiffPending
                ? "Pinned resource, new file, diff, and preview available"
                : previewPending
                  ? "Pinned resource, new Preview available"
                  : fileOrDiffPending
                    ? "Pinned resource, new file or diff available"
                    : "Pinned resource"
          }
          aria-pressed={following}
          title={followTitle}
          onClick={() => {
            useAgentChangesState.getState().select(false);
            selectAgentPaneView(null);
            useAgentArtifactFollowStore.getState().followLatest(focusedOwner);
            requestAnimationFrame(() => {
              scrollRef.current
                ?.querySelector<HTMLElement>(
                  '[role="tab"][aria-selected="true"]',
                )
                ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
            });
          }}
        >
          {following ? (
            <Eye size={14} strokeWidth={1.9} aria-hidden="true" />
          ) : (
            <Pin size={14} strokeWidth={1.9} aria-hidden="true" />
          )}
          <span>{modeLabel}</span>
          {pendingLabel ? (
            <span
              className="agent-artifact-pane__follow-new"
              aria-hidden="true"
            >
              {pendingLabel}
            </span>
          ) : null}
        </button>
      ) : null}
    </>
  );
}
