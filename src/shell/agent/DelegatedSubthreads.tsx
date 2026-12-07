import { useEffect, useState } from "react";
import { create } from "zustand";
import { useWorkbenchStore } from "../../app/store";
import { isTauriRuntime, listenNative } from "../../ports/desktopRuntime";
import { invokeNative } from "../../ports/nativeInvoke";
import { useSideChatState } from "../../shared/state/sideChatState";
import { formatModelDisplayName } from "../../domain/modelDisplayName";
import { PickerLogo } from "../../ui/PickerLogo";
import { lucideIcon } from "../../ui/leanIconCore";
import { ChevronDown, ChevronRight, Square } from "../../ui/leanIcons";
import "./delegated-subthreads.css";

export interface DelegatedSubthreadSummary {
  childChatId: string;
  projectId: string;
  parentChatId: string;
  rootChatId: string;
  title: string;
  role: string;
  depth: number;
  bindingId: string | null;
  modelId: string | null;
  accessMode: string;
  workspaceMode: string;
  status: string;
  turnCount: number;
  changedFilesCount: number;
  needsApproval: boolean;
  needsInput: boolean;
  createdAt: number;
  updatedAt: number;
}

// eslint-disable-next-line react-refresh/only-export-components -- store co-located with delegated subthreads view chunk
export const useDelegatedSubthreadsStore = create<{
  byProject: Readonly<Record<string, readonly DelegatedSubthreadSummary[]>>;
  loadedProjects: Readonly<Record<string, boolean>>;
}>(() => ({ byProject: {}, loadedProjects: {} }));

const EMPTY: readonly DelegatedSubthreadSummary[] = [];
let listening = false;
const inFlight = new Set<string>();

// eslint-disable-next-line react-refresh/only-export-components -- refresh helper co-located with delegated subthreads store
export async function refreshProjectDelegatedSubthreads(projectId: string) {
  if (!projectId || !isTauriRuntime() || inFlight.has(projectId)) return;
  if (!listening) {
    listening = true;
    void listenNative<{ projectId?: string }>(
      "delegated-subthreads-changed-v1",
      (event) => {
        if (event.payload?.projectId)
          void refreshProjectDelegatedSubthreads(event.payload.projectId);
      },
    ).catch(() => {
      listening = false;
    });
  }
  inFlight.add(projectId);
  try {
    const items = await invokeNative<DelegatedSubthreadSummary[]>(
      "list_delegated_subthreads_command",
      { request: { projectId } },
    );
    if (Array.isArray(items)) {
      useDelegatedSubthreadsStore.setState((state) => ({
        byProject: { ...state.byProject, [projectId]: items },
        loadedProjects: { ...state.loadedProjects, [projectId]: true },
      }));
    }
  } catch {
    // Non-fatal.
  } finally {
    inFlight.delete(projectId);
  }
}

function useProjectSubthreads(
  projectId: string | null | undefined,
  enabled = true,
): readonly DelegatedSubthreadSummary[] {
  const items = useDelegatedSubthreadsStore((state) =>
    projectId ? (state.byProject[projectId] ?? EMPTY) : EMPTY,
  );
  useEffect(() => {
    if (
      enabled &&
      projectId &&
      !useDelegatedSubthreadsStore.getState().loadedProjects[projectId]
    ) {
      void refreshProjectDelegatedSubthreads(projectId);
    }
  }, [enabled, projectId]);
  return items;
}

async function openDelegatedSubthread(
  projectId: string,
  parentChatId: string,
  childChatId: string,
  splitBesideParent: boolean,
): Promise<void> {
  if (isTauriRuntime()) {
    try {
      await invokeNative("open_delegated_subthread_command", {
        request: { projectId, childChatId },
      });
    } catch {
      return;
    }
  }
  const wb = useWorkbenchStore.getState();
  if (
    !wb.tabs.some((tab) => tab.id === childChatId) &&
    wb.project?.id === projectId
  ) {
    const entry = (
      useDelegatedSubthreadsStore.getState().byProject[projectId] ?? []
    ).find((item) => item.childChatId === childChatId);
    useWorkbenchStore.setState((state) => ({
      tabs: state.tabs.some((tab) => tab.id === childChatId)
        ? state.tabs
        : [
            ...state.tabs,
            {
              id: childChatId,
              kind: "chat" as const,
              title: entry ? `Chat: ${entry.title}` : "Chat: Sub-thread",
              position: state.tabs.length,
              pinned: false,
              dirty: false,
              status: entry?.status === "working" ? "working" : "idle",
              updatedAt: entry?.updatedAt ?? Date.now(),
            },
          ],
    }));
  }
  useSideChatState.setState({
    pairedId: splitBesideParent ? childChatId : null,
    pairedSub: splitBesideParent
      ? { id: childChatId, projectId, parentChatId }
      : null,
  });
  void useWorkbenchStore.getState().activateTab(childChatId);
}

async function cancelDelegatedSubthread(
  projectId: string,
  childChatId: string,
): Promise<void> {
  if (isTauriRuntime()) {
    await invokeNative("cancel_delegated_subthread_command", {
      request: { projectId, childChatId },
    });
    await refreshProjectDelegatedSubthreads(projectId);
  } else {
    useDelegatedSubthreadsStore.setState((state) => ({
      byProject: {
        ...state.byProject,
        [projectId]: (state.byProject[projectId] ?? []).map((item) =>
          item.childChatId === childChatId
            ? { ...item, status: "cancelled", needsApproval: false }
            : item,
        ),
      },
    }));
  }
}

const SplitIcon = lucideIcon("columns-2", ["M3 3h18v18H3z", "M12 3v18"]);

function statusTone(item: DelegatedSubthreadSummary): string {
  if (item.needsApproval || item.needsInput) return "attention";
  if (item.status === "working") return "working";
  if (item.status === "completed") return "completed";
  if (item.status === "failed") return "failed";
  return "idle";
}

function statusLabel(item: DelegatedSubthreadSummary): string {
  if (item.needsApproval) return "Needs approval";
  if (item.needsInput) return "Needs input";
  if (item.status === "working") return "Working";
  if (item.status === "completed") return "Done";
  if (item.status === "failed") return "Failed";
  if (item.status === "cancelled") return "Cancelled";
  return "Idle";
}

export function SubthreadRailList({
  projectId,
  parentChatId,
  activeTabId,
  enabled = true,
  items: explicitItems,
}: {
  projectId: string;
  parentChatId: string;
  activeTabId: string | null;
  enabled?: boolean;
  items?: readonly DelegatedSubthreadSummary[];
}) {
  const storeItems = useProjectSubthreads(projectId, enabled && !explicitItems);
  const items = (explicitItems ?? storeItems).filter(
    (item) => item.parentChatId === parentChatId,
  );
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const activeCount = items.filter((item) => item.status === "working").length;
  const attentionCount = items.filter(
    (item) => item.needsApproval || item.needsInput,
  ).length;
  const hasLive = activeCount > 0 || attentionCount > 0;
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
  const expanded = userExpanded ?? hasLive;

  if (items.length === 0) return null;

  const pillText =
    attentionCount > 0
      ? `${attentionCount} needs approval`
      : activeCount > 0
        ? `${activeCount} active`
        : `${items.length}`;

  return (
    <div className="subthread-rail" aria-label="Delegated sub-threads">
      <button
        type="button"
        className="subthread-rail__toggle"
        aria-expanded={expanded}
        onClick={() => setUserExpanded(!expanded)}
      >
        {expanded ? (
          <ChevronDown size={12} aria-hidden="true" />
        ) : (
          <ChevronRight size={12} aria-hidden="true" />
        )}
        <span>Sub-threads</span>
        <span
          className={`subthread-rail__pill${attentionCount > 0 ? " subthread-rail__pill--attention" : ""}`}
        >
          {pillText}
        </span>
      </button>
      {expanded
        ? items.map((item) => {
            const harness = harnesses.find(
              (h) => h.bindingId === item.bindingId,
            );
            const active = activeTabId === item.childChatId;
            return (
              <div
                key={item.childChatId}
                className={`subthread-rail__row${active ? " subthread-rail__row--active" : ""}`}
              >
                <button
                  type="button"
                  className="subthread-rail__open"
                  title={`${item.title} · ${harness?.name ?? item.bindingId ?? "Agent"} · ${statusLabel(item)}`}
                  onClick={() =>
                    void openDelegatedSubthread(
                      projectId,
                      parentChatId,
                      item.childChatId,
                      false,
                    )
                  }
                >
                  <PickerLogo icon={harness?.brand ?? "generic"} />
                  <span className="subthread-rail__title">{item.title}</span>
                  {item.role ? (
                    <span className="subthread-rail__role">{item.role}</span>
                  ) : null}
                  <span
                    className={`subthread-rail__dot subthread-rail__dot--${statusTone(item)}`}
                    aria-label={statusLabel(item)}
                  />
                </button>
                <button
                  type="button"
                  className="subthread-rail__split"
                  aria-label={`Open ${item.title} beside parent`}
                  title="Open beside parent"
                  onClick={() =>
                    void openDelegatedSubthread(
                      projectId,
                      parentChatId,
                      item.childChatId,
                      true,
                    )
                  }
                >
                  <SplitIcon size={12} aria-hidden="true" />
                </button>
              </div>
            );
          })
        : null}
    </div>
  );
}

export function OverviewSubthreadsSection({
  projectId,
  parentChatId,
  items: explicitItems,
  onDone,
}: {
  projectId: string;
  parentChatId: string;
  items?: readonly DelegatedSubthreadSummary[];
  onDone: () => void;
}) {
  const storeItems = useProjectSubthreads(projectId, !explicitItems);
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const owned = (explicitItems ?? storeItems).filter(
    (item) => item.parentChatId === parentChatId,
  );
  if (owned.length === 0) return null;
  return (
    <section aria-label="Sub-threads">
      <div className="agent-overview__heading">
        Sub-threads ({owned.length})
      </div>
      <div className="overview-subthreads__list">
        {owned.map((item) => {
          const harness = harnesses.find((h) => h.bindingId === item.bindingId);
          const subtitle = [
            harness?.name ?? item.bindingId ?? "Agent",
            item.modelId ? formatModelDisplayName(item.modelId) : null,
            item.role,
            statusLabel(item),
            item.turnCount > 0 ? `${item.turnCount}t` : null,
            item.changedFilesCount > 0 ? `${item.changedFilesCount}f` : null,
          ]
            .filter(Boolean)
            .join(" · ");
          return (
            <div key={item.childChatId} className="overview-subthreads__item">
              <PickerLogo icon={harness?.brand ?? "generic"} />
              <div className="overview-subthreads__meta">
                <span className="overview-subthreads__title">{item.title}</span>
                <span className="overview-subthreads__detail">{subtitle}</span>
              </div>
              <div className="overview-subthreads__actions">
                <button
                  type="button"
                  className="button button--compact"
                  onClick={() => {
                    void openDelegatedSubthread(
                      projectId,
                      parentChatId,
                      item.childChatId,
                      false,
                    );
                    onDone();
                  }}
                >
                  Open
                </button>
                <button
                  type="button"
                  className="button button--compact"
                  aria-label={`Split ${item.title} beside parent`}
                  onClick={() => {
                    void openDelegatedSubthread(
                      projectId,
                      parentChatId,
                      item.childChatId,
                      true,
                    );
                    onDone();
                  }}
                >
                  Split
                </button>
                {item.status === "working" ? (
                  <button
                    type="button"
                    className="button button--compact"
                    aria-label={`Stop ${item.title}`}
                    onClick={() =>
                      void cancelDelegatedSubthread(projectId, item.childChatId)
                    }
                  >
                    <Square size={11} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
