import {
  readWorkbenchNavigationSnapshot,
  readWorkbenchTabs,
  useNativeTransitionEpoch,
  useOpenProjectId,
  useProjectGeneration,
  useProjectTransitioning,
} from "../../app/workbenchReads";
import { useEffect, useLayoutEffect, useRef } from "react";
import type {
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { acpDesktop, isRecentDeltaRevision } from "../../services/acpDesktop";
import { mirrorAgentRailStatuses } from "./useAgentRailProjection";

const MAX_DIRTY_CHATS = 64;
const STATUS_COALESCE_MS = 200;
export function useAgentRailStatus(visible: boolean) {
  const visibility = useRef(visible);
  const wake = useRef<(() => void) | null>(null);
  useLayoutEffect(() => {
    visibility.current = visible;
    if (visible) wake.current?.();
  }, [visible]);
  const projectId = useOpenProjectId() ?? undefined;
  const generation = useProjectGeneration();
  const epoch = useNativeTransitionEpoch();
  const transitioning = useProjectTransitioning();
  useEffect(() => {
    if (!isTauriRuntime() || !projectId || transitioning) return;
    let disposed = false;
    let pending = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let unlisten: (() => void) | undefined;
    const dirty = new Set<string>();
    let rescanIndex: number | null = null;
    const current = () => {
      const state = readWorkbenchNavigationSnapshot();
      return (
        !disposed &&
        !state.projectTransitioning &&
        state.project?.id === projectId &&
        state.projectGeneration === generation &&
        state.nativeTransitionEpoch === epoch
      );
    };
    const refresh = async () => {
      if (!current() || !visibility.current || pending) return;
      if (!dirty.size && rescanIndex !== null) {
        const tabs = readWorkbenchTabs();
        while (rescanIndex < tabs.length && dirty.size < MAX_DIRTY_CHATS) {
          const tab = tabs[rescanIndex++];
          if (tab.kind === "chat") dirty.add(tab.id);
        }
        if (rescanIndex >= tabs.length) rescanIndex = null;
      }
      pending = true;
      const batch = Array.from(dirty);
      dirty.clear();
      if (batch.length > 0) {
        const pages = await acpDesktop
          .getChatStatuses({
            projectId: projectId as SageProjectId,
            projectGeneration: String(epoch) as ProjectGeneration,
            chatIds: batch as SageChatId[],
          })
          .catch(() => null);
        if (pages && current()) mirrorAgentRailStatuses(pages);
      }
      pending = false;
      schedule();
    };
    const schedule = () => {
      if (
        !current() ||
        !visibility.current ||
        pending ||
        timer ||
        (!dirty.size && rescanIndex === null)
      )
        return;
      timer = setTimeout(() => {
        timer = undefined;
        void refresh();
      }, STATUS_COALESCE_MS);
    };
    const findChat = (id: string) =>
      readWorkbenchTabs().find((t) => t.kind === "chat" && t.id === id);
    const enqueue = (chatId: string) => {
      if (!current() || !findChat(chatId)) return;
      if (dirty.size < MAX_DIRTY_CHATS) dirty.add(chatId);
      else if (!dirty.has(chatId)) rescanIndex ??= 0;
      schedule();
    };
    wake.current = schedule;
    void acpDesktop
      .subscribeProjectionChanges((event) => {
        if (event.projectId !== projectId) return;
        if (
          isRecentDeltaRevision(event.chatId, event.projectionRevision) &&
          findChat(event.chatId)?.status === "working"
        )
          return;
        enqueue(event.chatId);
      })
      .then((dispose) => {
        if (!current()) return dispose();
        unlisten = dispose;
        for (const tab of readWorkbenchTabs()) {
          if (tab.kind === "chat") enqueue(tab.id);
        }
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      wake.current = null;
      clearTimeout(timer);
      dirty.clear();
      unlisten?.();
    };
  }, [projectId, generation, epoch, transitioning]);
}

export default function AgentRailStatusObserver({
  visible,
}: {
  visible: boolean;
}) {
  useAgentRailStatus(visible);
  return null;
}
