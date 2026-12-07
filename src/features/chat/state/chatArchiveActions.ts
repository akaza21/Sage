import type { StateCreator } from "zustand";

import {
  archiveChatLayout,
  restoreChatLayout,
} from "../../../domain/chatArchive";
import type { ProjectLayoutRequest } from "../../../domain/chat";
import type { BootstrapSnapshot } from "../../../domain/project";
import type { ProjectTransitionResult } from "../../../domain/project";
import { invokeNative } from "../../../ports/nativeInvoke";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import type { ChatActionReport, ChatRowAction } from "../../../app/storeTypes";
import {
  commitIdentityChatResult,
  createChatTransitionContext,
  errorMessage,
  flushBeforeChatMutation,
  matchesExactLayout,
  type ProjectionOutcome,
} from "../../../app/chat/chatTransitions";
import { currentProjectLayout } from "../../../app/project/projectProjection";
import type { WorkbenchState } from "../../../app/storeTypes";

type Creator = StateCreator<WorkbenchState, [], [], unknown>;
type Set = Parameters<Creator>[0];
type Get = Parameters<Creator>[1];

function archivedChat(
  state: WorkbenchState,
  foreign: boolean,
  projectId: string | undefined,
  chatId: string,
) {
  return foreign
    ? [...state.projects, ...state.unscopedChats]
        .find((item) => item.id === projectId)
        ?.railArchived?.find((chat) => chat.id === chatId)
    : state.archivedChats.find((chat) => chat.id === chatId);
}

export function createChatArchiveActions(set: Set, get: Get) {
  const { chat } = getWorkbenchPorts();
  const { runChatTransition, commitIdentityChat } = createChatTransitionContext(
    set,
    get,
  );

  const runRowAction = async (
    action: ChatRowAction,
    chatId: string,
    projectId: string | undefined,
    report: ChatActionReport,
    run: () => Promise<boolean>,
  ) => {
    set({ chatRowError: null });
    const rowProjectId = projectId ?? currentProjectLayout(get())?.projectId;
    const committed = await run();
    const { error, phase } = get();
    if (
      report === "row" &&
      !committed &&
      rowProjectId &&
      error &&
      phase !== "error"
    ) {
      set({
        error: null,
        chatRowError: {
          projectId: rowProjectId,
          chatId,
          action,
          message: error,
        },
      });
    }
    return committed;
  };

  const runForeign = (
    failedMessage: string,
    invoke: (epoch: number) => Promise<ProjectTransitionResult>,
  ) =>
    commitIdentityChat(failedMessage, () =>
      invoke(get().nativeTransitionEpoch),
    );

  const runLocalLayout = async (
    action: "archive" | "restore",
    build: (current: ProjectLayoutRequest) => ProjectLayoutRequest,
    invoke: (
      current: ProjectLayoutRequest,
      epoch: number,
    ) => Promise<ProjectTransitionResult>,
    isCommitted: (snapshot: BootstrapSnapshot) => boolean,
  ) => {
    const current = currentProjectLayout(get());
    if (!current) return false;
    let requested: ProjectLayoutRequest;
    try {
      requested = build(current);
    } catch (error) {
      set({ projectTransitioning: false, error: errorMessage(error) });
      return false;
    }
    const expectedTransitionEpoch = get().nativeTransitionEpoch;
    const outcome = await runChatTransition({
      action,
      expectedTransitionEpoch,
      invoke: () => invoke(current, expectedTransitionEpoch),
      classify: (snapshot): ProjectionOutcome =>
        isCommitted(snapshot) && matchesExactLayout(snapshot, requested)
          ? "committed"
          : !isCommitted(snapshot) && matchesExactLayout(snapshot, current)
            ? "unchanged"
            : "diverged",
    });
    return outcome === "committed";
  };

  return {
    archiveChat: (
      chatId: string,
      projectId?: string,
      report: ChatActionReport = "workbench",
    ) =>
      runRowAction("archive", chatId, projectId, report, () =>
        archiveAttachedChat(chatId, projectId),
      ),

    restoreChat: (
      chatId: string,
      projectId?: string,
      report: ChatActionReport = "workbench",
    ) =>
      runRowAction("restore", chatId, projectId, report, () =>
        restoreArchivedChat(chatId, projectId),
      ),

    deleteChat: (chatId: string, projectId?: string) => {
      const sourceProjectId =
        projectId ?? currentProjectLayout(get())?.projectId;
      return runRowAction("delete", chatId, sourceProjectId, "row", () =>
        deleteArchivedChat(chatId, sourceProjectId),
      );
    },
  };

  async function archiveAttachedChat(chatId: string, projectId?: string) {
    const s = get();
    const initial = currentProjectLayout(s);
    const sourceProjectId = projectId ?? initial?.projectId;
    const attachedChats = initial?.tabs.filter((tab) => tab.kind === "chat");
    const foreign =
      typeof sourceProjectId === "string" &&
      sourceProjectId !== initial?.projectId;
    const foreignChats =
      [...s.projects, ...s.unscopedChats].find(
        (item) => item.id === sourceProjectId,
      )?.railChats ?? [];
    const allowEmpty =
      s.unscopedChats.some((item) => item.id === sourceProjectId) ||
      (s.project?.id === sourceProjectId && s.project?.isInternal === true);
    if (
      !initial ||
      !sourceProjectId ||
      s.projectTransitioning ||
      (!foreign &&
        (!attachedChats?.some((tab) => tab.id === chatId) ||
          (attachedChats.length <= 1 && !allowEmpty))) ||
      (foreign &&
        (!foreignChats.some((chat) => chat.id === chatId) ||
          (foreignChats.length <= 1 && !allowEmpty)))
    ) {
      if (
        (!foreign && attachedChats?.length === 1) ||
        (foreign && foreignChats.length === 1)
      ) {
        set({ error: "The last attached chat cannot be archived" });
      }
      return false;
    }
    if (!(await flushBeforeChatMutation(set, get, "Chat archive")))
      return false;
    const current = currentProjectLayout(get());
    if (
      !current ||
      (!foreign && !current.tabs.some((tab) => tab.id === chatId))
    ) {
      set({
        projectTransitioning: false,
        error: "Chat archive target disappeared before mutation",
      });
      return false;
    }
    if (foreign) {
      return runForeign("native chat archive did not commit", (epoch) =>
        chat.archiveChat(
          { projectId: sourceProjectId, chatId, currentLayout: current },
          epoch,
        ),
      );
    }
    return runLocalLayout(
      "archive",
      (layout) => archiveChatLayout(layout, chatId, allowEmpty),
      (layout, epoch) =>
        chat.archiveChat(
          { projectId: layout.projectId, chatId, currentLayout: layout },
          epoch,
        ),
      (snapshot) => snapshot.archivedChats.some((c) => c.id === chatId),
    );
  }

  async function restoreArchivedChat(chatId: string, projectId?: string) {
    const s = get();
    const initial = currentProjectLayout(s);
    const sourceProjectId = projectId ?? initial?.projectId;
    const foreign =
      typeof sourceProjectId === "string" &&
      sourceProjectId !== initial?.projectId;
    const archived = archivedChat(s, foreign, sourceProjectId, chatId);
    if (!initial || !sourceProjectId || !archived || s.projectTransitioning) {
      return false;
    }
    if (!(await flushBeforeChatMutation(set, get, "Chat restore")))
      return false;
    const s1 = get();
    const current = currentProjectLayout(s1);
    const currentArchived = archivedChat(s1, foreign, sourceProjectId, chatId);
    if (!current || !currentArchived) {
      set({
        projectTransitioning: false,
        error: "Archived chat disappeared before restore",
      });
      return false;
    }
    if (foreign) {
      return runForeign("native chat restore did not commit", (epoch) =>
        chat.restoreChat(
          { projectId: sourceProjectId, chatId, currentLayout: current },
          epoch,
        ),
      );
    }
    return runLocalLayout(
      "restore",
      (layout) => restoreChatLayout(layout, currentArchived),
      (layout, epoch) =>
        chat.restoreChat(
          { projectId: layout.projectId, chatId, currentLayout: layout },
          epoch,
        ),
      (snapshot) => !snapshot.archivedChats.some((c) => c.id === chatId),
    );
  }

  async function deleteArchivedChat(chatId: string, projectId?: string) {
    const activeProjectId = currentProjectLayout(get())?.projectId;
    const sourceProjectId = projectId ?? activeProjectId;
    const foreign = sourceProjectId !== activeProjectId;
    if (
      !sourceProjectId ||
      !archivedChat(get(), foreign, sourceProjectId, chatId) ||
      get().projectTransitioning
    ) {
      return false;
    }
    set({ projectTransitioning: true, error: null });
    return runForeign("native chat delete did not commit", (epoch) =>
      chat.deleteChat({ projectId: sourceProjectId, chatId }, epoch),
    );
  }
}

/**
 * Bulk cleanup in one native transition: `delete_archived_chats` deletes a
 * Project's archived Chats, `remove_project` the Project with all its Chats,
 * `delete_stale_chats` every Chat last used before a cutoff.
 * Permanent; callers confirm first.
 */
export async function cleanUpProjectData(
  { setState: set, getState: get }: { setState: Set; getState: Get },
  command: "delete_archived_chats" | "remove_project" | "delete_stale_chats",
  target: string | { cutoff: number },
) {
  if (get().projectTransitioning) return { committed: false, stopped: null };
  set({ projectTransitioning: true, error: null });
  const expectedTransitionEpoch = get().nativeTransitionEpoch;
  let stopped: string | null = null;
  const committed = await commitIdentityChatResult({
    set,
    get,
    ...createChatTransitionContext(set, get),
    failedMessage: "native cleanup did not commit",
    invoke: async () => {
      // Only the browser fixture's chat port carries cleanUp.
      const fixture = (
        getWorkbenchPorts().chat as {
          cleanUp?: (
            ...args: [typeof command, string, number]
          ) => Promise<ProjectTransitionResult>;
        }
      ).cleanUp;
      const result =
        fixture && typeof target === "string"
          ? await fixture(command, target, expectedTransitionEpoch)
          : await invokeNative<ProjectTransitionResult>(command, {
              ...(typeof target === "string" ? { projectId: target } : target),
              expectedTransitionEpoch,
            });
      // A cleanup that stopped part way still commits what it removed.
      if (result.committed) stopped = result.recoveryError;
      return result;
    },
  });
  if (stopped) set({ error: stopped });
  return { committed, stopped: stopped as string | null };
}
