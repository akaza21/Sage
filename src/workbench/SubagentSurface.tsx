import { useCallback, useMemo, useState } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import type { AcpChatPage } from "../domain/acp";
import type { AgentPaneView } from "./agentPaneViews";
import { formatDuration } from "../features/chat/transcriptSummary";
import type { ChildTranscript } from "../services/acpChildTranscript";
import { Maximize2 } from "../ui/leanIcons";
import { liveAgent, projectRecentAgents } from "./agentArtifactTabPresentation";
import {
  choiceName,
  invocationOf,
  subagentTimes,
  useNow,
} from "./SubagentResourceRows";
import {
  childRows,
  MAX_VISIBLE_CHILD_ITEMS,
  SubagentCapturedTranscript,
  SubagentReadableTranscript,
  type ChildRead,
} from "./SubagentChildTranscript";
import {
  childReadFor,
  MAX_STALE_RETRIES,
  useChildEpoch,
  useChildReads,
  type ChildReadResult,
} from "./subagentLiveness";

export { AgentTaskSubagentSummary } from "./AgentTaskSubagentSummary";

const MAX_CHILD_ACTIVITIES = 32;

type ReadState = {
  key: string;
  value: ChildTranscript | "error";
  good?: ChildRead;
  stale: number;
};

export function SubagentSurface({
  page,
  projectGeneration,
  itemId,
  agentKey,
  maximized = false,
  onToggleFullView,
}: {
  page: AcpChatPage;
  projectGeneration?: string;
  itemId: string;
  agentKey?: string;
  maximized?: boolean;
  onToggleFullView?: () => void;
}) {
  const turn = page.turns.find((candidate) =>
    candidate.items.some((item) => item.id === itemId),
  );
  const item = turn?.items.find((candidate) => candidate.id === itemId);
  const keys =
    item?.kind === "collaboration" ? (item.payload.agentKeys ?? []) : [];
  const superseded =
    !!turn &&
    page.currentSessionId !== undefined &&
    page.currentSessionId !== turn.sessionId;
  const childRead = useMemo(
    () => childReadFor(page, projectGeneration, itemId, agentKey),
    [page, projectGeneration, itemId, agentKey],
  );
  const canRead = !!childRead;
  const identity = childRead?.identity ?? "";
  const epoch = useChildEpoch(page);
  const recent = useMemo(
    () => (agentKey ? projectRecentAgents(page, page.chatId) : []),
    [page, agentKey],
  );
  const invocation =
    agentKey && !superseded ? invocationOf(page, itemId, agentKey) : null;
  const observed = invocation
    ? recent.find((agent) => agent.id === invocation)
    : undefined;
  const live = liveAgent(observed?.status);
  const [read, setRead] = useState<ReadState | null>(null);
  const [workOpenPref, setWorkOpenPref] = useState<{
    key: string;
    open: boolean;
  } | null>(null);
  const current = read?.key === identity ? read : null;
  const good = current?.good;
  const settled =
    !!good &&
    !live &&
    good.turns.every((child) => child.status !== "inProgress");
  const staleRetry =
    current &&
    typeof current.value === "object" &&
    current.value.kind === "stale"
      ? Math.min(current.stale, MAX_STALE_RETRIES)
      : 0;
  // Throttled to about once a second and never beside another read of
  // this child, shared with every other view of it.
  useChildReads(
    childRead,
    epoch,
    !settled && staleRetry < MAX_STALE_RETRIES,
    useCallback(
      (value: ChildReadResult) =>
        setRead((previous) => {
          const prior = previous?.key === identity ? previous : null;
          const stale = typeof value === "object" && value.kind === "stale";
          return {
            key: identity,
            value,
            // A failure never replaces the last full read.
            good:
              typeof value === "object" && "turns" in value
                ? value
                : prior?.good,
            stale: stale ? (prior?.stale ?? 0) + 1 : 0,
          };
        }),
      [identity],
    ),
  );
  const now = useNow(live);
  if (!turn || item?.kind !== "collaboration") return null;

  const label =
    observed?.label ??
    (item.payload.receiverLabels.length === 1
      ? item.payload.receiverLabels[0].trim() || "Subagent"
      : item.payload.operation === "started"
        ? item.payload.label
        : "Subagent");
  const time =
    observed && observed.status !== "unknown"
      ? subagentTimes(page, recent).get(observed.id)
      : null;
  const duration = time
    ? live
      ? formatDuration("Working", time.startedAt, Math.max(now, time.startedAt))
      : formatDuration("Worked", time.startedAt, time.updatedAt)
    : null;
  const spawn = good?.spawnModel;
  const model = spawn
    ? [
        choiceName(page, "model", spawn.model),
        spawn.reasoningEffort &&
          choiceName(page, "thought_level", spawn.reasoningEffort),
      ]
        .filter(Boolean)
        .join(" · ")
    : null;

  const childIds = new Set<string>();
  for (const activity of turn.activities) {
    if (activity.parentItemId === itemId) childIds.add(activity.id);
  }
  for (let depth = 0; depth < 3; depth += 1) {
    for (const activity of turn.activities) {
      if (activity.parentActivityId && childIds.has(activity.parentActivityId))
        childIds.add(activity.id);
    }
  }
  const childItems = turn.items
    .filter(
      (candidate) =>
        candidate.id !== itemId &&
        candidate.activityId &&
        childIds.has(candidate.activityId),
    )
    .slice(0, MAX_CHILD_ACTIVITIES);
  const state = good ?? (current ? current.value : "loading");
  const rows = childRows(good);
  const visible = rows.slice(0, MAX_VISIBLE_CHILD_ITEMS);
  const workKey = `${identity}:${itemId}:${agentKey ?? ""}`;
  const defaultWorkExpanded =
    live ||
    !canRead ||
    !settled ||
    visible.every(
      (entry) => entry.kind !== "text" || entry.payload.role !== "assistant",
    );
  const workExpanded =
    workOpenPref?.key === workKey ? workOpenPref.open : defaultWorkExpanded;
  const toggleWork = () =>
    setWorkOpenPref({ key: workKey, open: !workExpanded });

  const rawSummary = item.payload.summary?.trim() || null;
  const promptText =
    rawSummary && rawSummary !== label && rawSummary !== item.payload.label
      ? rawSummary
      : null;
  const statusLabel =
    observed?.status === "working"
      ? "Working"
      : observed?.status === "starting"
        ? "Starting"
        : observed?.status === "done"
          ? "Done"
          : observed?.status === "stopped"
            ? "Stopped"
            : observed?.status === "failed"
              ? "Failed"
              : null;

  return (
    <section className="subagent-surface" aria-label="Subagent activity">
      <header>
        <div className="subagent-surface__bar">
          <h1>{label}</h1>
          {model ? (
            <span className="subagent-surface__model">{model}</span>
          ) : null}
          {statusLabel ? (
            <span
              className="subagent-surface__status"
              data-status={observed?.status}
            >
              {statusLabel}
            </span>
          ) : null}
          {onToggleFullView ? (
            <button
              type="button"
              className="subagent-surface__full-view"
              aria-pressed={maximized}
              onClick={onToggleFullView}
            >
              <Maximize2 size={13} aria-hidden="true" />
              <span>{maximized ? "Exit Full View" : "Full View"}</span>
            </button>
          ) : null}
        </div>
      </header>
      {superseded ? (
        <p>
          This subagent’s activity is from an earlier session and isn’t
          available here.
        </p>
      ) : canRead ? (
        <SubagentReadableTranscript
          state={state}
          rows={rows}
          visible={visible}
          settled={settled}
          duration={duration}
          live={live}
          workExpanded={workExpanded}
          onToggleWork={toggleWork}
          promptText={promptText}
        />
      ) : (
        <>
          <p className="subagent-surface__note">
            Bounded activity recorded in the originating turn. A full child
            transcript is not available in this harness projection.
          </p>
          <SubagentCapturedTranscript
            childItems={childItems}
            duration={duration}
            live={live}
            workExpanded={workExpanded}
            onToggleWork={toggleWork}
            promptText={promptText}
          />
        </>
      )}
      {keys.length > 1 ? (
        <p>
          This event includes {keys.length} subagents; individual child activity
          is not attributed without a matching projection.
        </p>
      ) : null}
    </section>
  );
}

/** A subagent's transcript resolved from the pane view's chat and source. */
export function SubagentPaneView({ view }: { view: AgentPaneView }) {
  const page = useStore(
    acpProjectionStoreFor(view.chatId),
    (state) => state.page,
  );
  const generation = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const [itemId, agentKey] = view.source?.split("\u0000") ?? [];
  return page && itemId && agentKey ? (
    <SubagentSurface
      page={page}
      projectGeneration={String(generation)}
      itemId={itemId}
      agentKey={agentKey}
    />
  ) : (
    <p role="status">This subagent is no longer in the chat.</p>
  );
}
