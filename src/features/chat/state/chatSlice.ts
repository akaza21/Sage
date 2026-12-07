import type { StateCreator } from "zustand";
import {
  canonicalChatName,
  canonicalChatTitle,
} from "../../../domain/chatTitle";
import type { BootstrapSnapshot } from "../../../domain/workbench";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { currentProjectLayout } from "../../../app/project/projectProjection";
import type { WorkbenchState } from "../../../app/storeTypes";
import {
  commitIdentityChatResult,
  createChatTransitionContext,
  errorMessage,
  flushBeforeChatMutation,
  matchesLayout,
  matchesRenameProjection,
  type ProjectionOutcome,
} from "../../../app/chat/chatTransitions";
import type { ChatSlice } from "./types";

const validId = (id: unknown): id is string =>
  typeof id === "string" && id.length > 0 && id.length <= 512;

export const createChatSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ChatSlice
> = (set, get) => {
  const { chat } = getWorkbenchPorts();
  const { applyProjection, loadAuthoritativeProjection, runChatTransition } =
    createChatTransitionContext(set, get);
  const commitIdentity = (
    failedMessage: string,
    invoke: Parameters<typeof commitIdentityChatResult>[0]["invoke"],
  ) =>
    commitIdentityChatResult({
      set,
      get,
      applyProjection,
      loadAuthoritativeProjection,
      failedMessage,
      invoke,
    });

  return {
    setChatProject: async (targetProjectId, sourceLayout, sourceComposer) => {
      const source = get();
      try {
        const { runSetChatProject } =
          await import("../../../app/chat/runSetChatProject");
        if (
          get().project?.id !== source.project?.id ||
          get().chatOwnershipEpoch !== source.chatOwnershipEpoch ||
          get().nativeTransitionEpoch !== source.nativeTransitionEpoch
        )
          return;
        const movedChatId = await runSetChatProject(
          get,
          chat,
          runChatTransition,
          targetProjectId,
          sourceLayout,
          sourceComposer,
        );
        if (
          movedChatId &&
          get().activeTabId === movedChatId &&
          get().draftFocusRequest === source.draftFocusRequest
        )
          set({ agentCenter: "chat" });
      } catch (error) {
        set({ error: errorMessage(error) });
      }
    },

    activateChat: async (chatId, requestedTabs, submission) => {
      const current = currentProjectLayout(get());
      const tabs = requestedTabs ?? current?.tabs;
      if (
        !current ||
        !tabs ||
        get().projectTransitioning ||
        !tabs.some((tab) => tab.id === chatId && tab.kind === "chat")
      )
        return;
      set({
        agentCenter: "chat",
        pendingFirstSend:
          get().pendingFirstSend === submission ? submission : null,
      });
      const expectedTransitionEpoch = get().nativeTransitionEpoch;
      const requested = { ...current, tabs, activeTabId: chatId };
      await runChatTransition({
        action: "activation",
        expectedTransitionEpoch,
        optimisticActiveTabId: chatId,
        invoke: () => chat.activateChat(requested, expectedTransitionEpoch),
        classify: (snapshot: BootstrapSnapshot) =>
          matchesLayout(snapshot, requested)
            ? "committed"
            : matchesLayout(snapshot, current)
              ? "unchanged"
              : "diverged",
      });
    },

    renameChat: async (chatId, title, projectId) => {
      const initial = currentProjectLayout(get());
      const sourceProjectId = projectId ?? initial?.projectId;
      const initialTarget = initial?.tabs.find(
        (t) => t.id === chatId && t.kind === "chat",
      );
      const foreign =
        typeof sourceProjectId === "string" &&
        sourceProjectId !== initial?.projectId;
      if (
        !sourceProjectId ||
        (!foreign && (!initial || !initialTarget)) ||
        get().projectTransitioning
      )
        return false;
      let canonicalName: string;
      let canonicalTitle: string;
      try {
        canonicalName = canonicalChatName(title);
        canonicalTitle = canonicalChatTitle(canonicalName);
      } catch (error) {
        set({ error: errorMessage(error) });
        return false;
      }
      if (!(await flushBeforeChatMutation(set, get, "Chat rename")))
        return false;
      const current = currentProjectLayout(get());
      const target = current?.tabs.find(
        (t) => t.id === chatId && t.kind === "chat",
      );
      if (!current || (!foreign && !target)) {
        set({
          projectTransitioning: false,
          error: "Chat rename target disappeared before mutation",
        });
        return false;
      }
      const epoch = get().nativeTransitionEpoch;
      if (foreign) {
        return commitIdentity("native Chat rename did not commit", () =>
          chat.renameChat(
            {
              projectId: sourceProjectId,
              chatId,
              title: canonicalName,
              currentLayout: current,
            },
            epoch,
          ),
        );
      }
      const previousTitle = target!.title;
      const outcome = await runChatTransition({
        action: "rename",
        expectedTransitionEpoch: epoch,
        invoke: () =>
          chat.renameChat(
            {
              projectId: current.projectId,
              chatId,
              title: canonicalName,
              currentLayout: current,
            },
            epoch,
          ),
        classify: (snapshot: BootstrapSnapshot): ProjectionOutcome =>
          matchesRenameProjection(snapshot, current, chatId, canonicalTitle)
            ? "committed"
            : matchesRenameProjection(snapshot, current, chatId, previousTitle)
              ? "unchanged"
              : "diverged",
      });
      return outcome === "committed";
    },

    openRailChat: async (projectId, chatId) => {
      if (!validId(projectId) || !validId(chatId) || get().projectTransitioning)
        return;
      if (get().project?.id === projectId) {
        await get().activateTab(chatId);
        return;
      }
      await get().switchProject(projectId);
      if (get().project?.id !== projectId || get().projectTransitioning) return;
      await get().activateTab(chatId);
    },

    pinChat: async (chatId, projectId) => {
      const sourceProjectId = projectId ?? get().project?.id;
      if (
        !validId(chatId) ||
        !validId(sourceProjectId) ||
        get().projectTransitioning
      )
        return;
      set({ projectTransitioning: true, error: null });
      const epoch = get().nativeTransitionEpoch;
      await commitIdentity("native Chat pin did not commit", () =>
        chat.pinChat({ projectId: sourceProjectId, chatId }, epoch),
      );
    },

    moveChat: async (chatId, targetProjectId, sourceProjectId) => {
      const current = currentProjectLayout(get());
      const source = sourceProjectId ?? current?.projectId;
      if (
        !current ||
        !source ||
        get().projectTransitioning ||
        !validId(chatId) ||
        !validId(targetProjectId) ||
        targetProjectId === source ||
        (source === current.projectId &&
          !current.tabs.some((t) => t.id === chatId && t.kind === "chat"))
      )
        return;
      set({ projectTransitioning: true, error: null });
      try {
        await get().flushActiveEditor();
        const latest = currentProjectLayout(get());
        if (!latest) throw new Error("active Project disappeared before move");
        const epoch = get().nativeTransitionEpoch;
        await commitIdentity("native Chat move did not commit", () =>
          chat.moveChat(
            {
              projectId: source,
              chatId,
              targetProjectId,
              currentLayout: latest,
            },
            epoch,
          ),
        );
      } catch (error) {
        set({ projectTransitioning: false, error: errorMessage(error) });
      }
    },

    createChat: async (projectId, chatId) => {
      const source = get();
      const { runCreateChat } = await import("../../../app/chat/runCreateChat");
      if (
        get().project?.id !== source.project?.id ||
        get().chatOwnershipEpoch !== source.chatOwnershipEpoch
      )
        return { status: "not-created" };
      return runCreateChat(
        {
          set,
          get,
          applyProjection,
          loadAuthoritativeProjection,
          chat,
        },
        projectId,
        chatId,
      );
    },
  };
};
