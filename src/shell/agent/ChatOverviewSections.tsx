import { useState, type ReactNode } from "react";
import {
  ChevronDown,
  ChevronRight,
  FileText,
  FileDiff,
  Globe2,
} from "../../ui/leanIcons";
import { Workflow } from "../../ui/leanIconNodesLazy";

import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { ArtifactSummary } from "../../features/artifacts";
import { openAgentArtifact } from "../../features/chat";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import { openAgentPaneView } from "../../shared/state/agentPaneViewOpen";
import type { TaskChange } from "./taskResourceProjection";

const MAX_COLLAPSED = 4;

export const countBadge = (count: number) => (
  <span className="agent-overview__badge">{count}</span>
);

export const overviewHeading = (text: string, count?: number) => (
  <strong className="agent-overview__heading">
    {text}
    {count !== undefined ? countBadge(count) : null}
  </strong>
);

export function CollapsibleOverviewSection({
  label,
  count,
  className,
  children,
}: {
  label: string;
  count?: number;
  className?: string;
  children: ReactNode;
}) {
  const [collapsed, setCollapsed] = useState(false);
  return (
    <section aria-label={label} className={className}>
      <button
        type="button"
        className="agent-overview__section-toggle"
        aria-expanded={!collapsed}
        onClick={() => setCollapsed((v) => !v)}
      >
        {collapsed ? (
          <ChevronRight size={13} aria-hidden="true" />
        ) : (
          <ChevronDown size={13} aria-hidden="true" />
        )}
        <span>{label}</span>
        {count !== undefined ? countBadge(count) : null}
      </button>
      {!collapsed ? children : null}
    </section>
  );
}

function diffStatsNode(a: number | null, d: number | null) {
  if (a === null && d === null) return null;
  return (
    <span className="agent-overview__diff-stats">
      {a !== null && <span data-s="+">+{a}</span>}
      {a !== null && d !== null && " "}
      {d !== null && <span data-s="-">-{d}</span>}
    </span>
  );
}

export function overviewRowButton(
  label: string,
  icon: ReactNode,
  onClick: () => void,
  opts?: {
    key?: string;
    ariaLabel?: string;
    detail?: ReactNode;
    disabled?: boolean;
    title?: string;
    cls?: string;
  },
) {
  return (
    <button
      key={opts?.key ?? label}
      className={`agent-overview__row${opts?.cls ? ` ${opts.cls}` : ""}`}
      type="button"
      aria-label={opts?.ariaLabel ?? label}
      disabled={opts?.disabled}
      title={opts?.title}
      onClick={onClick}
    >
      {icon}
      <span>{label}</span>
      {opts?.detail}
    </button>
  );
}

export const sessionBelongsToChat = (
  page: AcpChatPage | null | undefined,
  sessionId: string,
) =>
  Boolean(
    page &&
    (page.currentSessionId === sessionId ||
      page.sessions?.some((s) => s.id === sessionId)),
  );

export function openTaskChangeItem(
  item: TaskChange,
  target: "file" | "diff" | "workingTreeDiff",
  finish: (run: () => void) => void,
) {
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
}

export function ChatArtifactsSection({
  chatId,
  artifacts,
  onSelect,
  onOpenAll,
  maxCollapsed = MAX_COLLAPSED,
}: {
  chatId: string;
  artifacts: readonly ArtifactSummary[];
  onSelect: (run: () => void) => void;
  onOpenAll?: () => void;
  maxCollapsed?: number;
}) {
  const [expanded, setExpanded] = useState(false);
  if (!artifacts.length) return null;
  const visible =
    expanded || artifacts.length <= maxCollapsed
      ? artifacts
      : artifacts.slice(0, maxCollapsed);
  return (
    <CollapsibleOverviewSection label="Artifacts" count={artifacts.length}>
      {visible.map((a) => {
        const Icon =
          a.kind === "diagram"
            ? Workflow
            : a.kind === "html"
              ? Globe2
              : FileText;
        const detail =
          a.unresolvedAnnotationCount > 0
            ? `v${a.version} · ${a.unresolvedAnnotationCount} open`
            : `v${a.version}`;
        return overviewRowButton(
          a.title,
          <Icon size={15} aria-hidden="true" />,
          () =>
            onSelect(() => {
              useSubagentPaneStore.getState().select(false);
              openAgentPaneView(
                { chatId, kind: "artifact", title: a.title, source: a.id },
                a.id,
              );
            }),
          {
            key: a.id,
            ariaLabel: `Open artifact ${a.title}`,
            title: a.summary || a.title,
            detail,
          },
        );
      })}
      {artifacts.length > maxCollapsed ? (
        <button
          className="agent-task-header__view-all"
          type="button"
          onClick={() => (onOpenAll ? onOpenAll() : setExpanded((v) => !v))}
        >
          {onOpenAll || !expanded ? "See all" : "Show less"}
        </button>
      ) : null}
    </CollapsibleOverviewSection>
  );
}

export function ChatChangesSection({
  changes,
  totalCount = changes.length,
  validPage,
  page,
  finish,
  onViewAll,
  maxInline = MAX_COLLAPSED,
  seeAllLabel,
}: {
  changes: readonly TaskChange[];
  totalCount?: number;
  validPage: boolean;
  page: AcpChatPage | null;
  finish: (run: () => void) => void;
  onViewAll: () => void;
  maxInline?: number;
  seeAllLabel?: string;
}) {
  const count = Math.max(changes.length, totalCount);
  if (!count) return null;
  return (
    <CollapsibleOverviewSection label="Changed files" count={count}>
      {changes.slice(0, maxInline).map((c) =>
        overviewRowButton(
          c.label,
          <FileDiff size={15} aria-hidden="true" />,
          () =>
            openTaskChangeItem(
              c,
              c.diffRef ? "diff" : "workingTreeDiff",
              finish,
            ),
          {
            key: `${c.resource.rootId}:${c.label}`,
            cls: "agent-overview__change",
            ariaLabel: `Diff ${c.label}`,
            disabled:
              !validPage || !sessionBelongsToChat(page, c.owner.sessionId),
            title: c.label,
            detail: diffStatsNode(c.additions, c.deletions),
          },
        ),
      )}
      {count > maxInline || (count > 0 && changes.length === 0) ? (
        <button
          className="agent-task-header__view-all"
          type="button"
          onClick={onViewAll}
        >
          {seeAllLabel ??
            (changes.length === 0
              ? "View in Changes"
              : `View all ${count} changes`)}
        </button>
      ) : null}
    </CollapsibleOverviewSection>
  );
}
