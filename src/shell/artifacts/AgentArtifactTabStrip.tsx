import { Eye, GitCompareArrows, Globe2, X } from "../../ui/leanIcons";
import { useChatArtifacts } from "../../features/artifacts/chatArtifactsStore";
import { AgentPaneViewTabs } from "./AgentPaneViewTabs";
import { AgentArtifactFollowButton } from "./AgentArtifactFollowButton";

import type {
  SubagentPaneTab,
  SubagentPaneTarget,
} from "../../app/subagentPaneStore";
import { useRef, type ReactNode } from "react";
import { SpacesPart } from "../registerShellWorkbenchSlots";
import { useResourceTabStrip } from "../tabs/useResourceTabStrip";

import {
  agentArtifactPendingTargets,
  sameAgentArtifactTarget,
  type AgentArtifactFollowRecord,
  type AgentArtifactTarget,
  useAgentArtifactFollowStore,
} from "../../app/chat/agentArtifactFollowStore";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import type { WorkbenchTab } from "../../domain/workbench";
import { FileKindIcon } from "../../features/files/explorer/FileKindIcon";
import { BrowserFavicon } from "../../ui/browserFavicon";
import { artifactChipStatsForTab } from "./artifactChipStats";
import {
  clearPaneOverlays,
  selectAgentPaneView,
  type AgentPaneView,
} from "../../shared/state/agentPaneViews";
import {
  AgentArtifactExpandedView as ExpandedView,
  type AgentArtifactExpandedViewProps,
} from "./AgentArtifactExpandedView";
import "./AgentArtifactPaneTabs.css";

export function AgentArtifactExpandedView(
  props: Omit<AgentArtifactExpandedViewProps, "renderTabStrip">,
) {
  return (
    <ExpandedView
      {...props}
      renderTabStrip={(tabProps) => <AgentArtifactTabStrip {...tabProps} />}
    />
  );
}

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
  const previewPending = pendingTargets.some(
    (target) => target.kind === "preview",
  );
  const descriptionIdForTab = (index: number) =>
    `agent-artifact-pending-${index}`;
  const clearPane = () => {
    clearPaneOverlays();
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
      <nav className="tab-strip" aria-label="Files & preview tabs">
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
            const fullPath = tab.resource?.relativePath ?? tab.title;
            const basename = fullPath.split("/").at(-1) ?? fullPath;
            const directory = fullPath.slice(
              0,
              fullPath.length - basename.length,
            );
            const isBrowser = tab.kind === "browser";
            const kindLabel =
              tab.kind === "file" ? "File" : isBrowser ? "Browser" : "Diff";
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
                data-browser-tab-id={isBrowser ? tab.id : undefined}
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
                  ) : isBrowser ? (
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
                {isBrowser ? (
                  <SpacesPart
                    part="BrowserTabPinButton"
                    tab={tab}
                    projectId={focusedOwner?.projectId ?? null}
                    onCloseTab={closeTab}
                  />
                ) : null}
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
      <AgentArtifactFollowButton
        focusedOwner={focusedOwner}
        record={record}
        availableCount={availableTargets.length}
        pendingTargets={pendingTargets}
        scrollRef={scrollRef}
        clearPane={clearPane}
      />
    </>
  );
}
