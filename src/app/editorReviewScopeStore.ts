import { create } from "zustand";

import type { AgentDiffRef } from "../domain/agentDiff";
import { resourceKey, sameResource } from "../domain/resourceIdentity";
import type { RepositoryRef, ResourceRef } from "../domain/workbench";
import { enterEditorModeFromChat } from "../workbench/workbenchWindowMode";
import { pinAgentChatOwner } from "./agentChatOwner";
import { useWorkbenchStore } from "./store";

export const MAX_EDITOR_REVIEW_FILES = 300;
export const OPEN_REVIEW_IN_EDITOR_EVENT = "sage:open-review-in-editor";
export const EDITOR_REVIEW_CHANGE_EVENT = "sage:editor-review-change";

export type EditorReviewScope = "thisTurn" | "thisChat" | "allGit";
export type EditorChatPopoverMode = "floating" | "docked" | "pill" | "closed";

export interface EditorReviewFile {
  resource: ResourceRef;
  diffRef?: AgentDiffRef;
  repository?: RepositoryRef;
  operation?: string;
  additions?: number | null;
  deletions?: number | null;
  gitScope?: "staged" | "unstaged";
  /** True when the file belongs to the latest turn; defaults to true when omitted. */
  inTurn?: boolean;
  /** True when committed during the turn and possibly absent from live git status. */
  committedInTurn?: boolean;
}

export interface EditorReviewSession {
  projectId: string;
  chatId: string;
  sessionId: string | null;
  turnId: string | null;
  scope: EditorReviewScope;
  files: readonly EditorReviewFile[];
  chatFiles?: readonly EditorReviewFile[];
  activePath: string | null;
  popoverMode: EditorChatPopoverMode;
}

export interface EnterEditorReviewSessionPayload {
  projectId: string;
  chatId: string;
  sessionId?: string | null;
  turnId?: string | null;
  scope?: EditorReviewScope;
  files: readonly EditorReviewFile[];
  turnFiles?: readonly EditorReviewFile[];
  chatFiles?: readonly EditorReviewFile[];
  activePath?: string | null;
  activeResource?: ResourceRef | null;
  popoverMode?: EditorChatPopoverMode;
}

interface EditorReviewScopeStore {
  session: EditorReviewSession | null;
  lastExpandedPopoverMode: "floating" | "docked";
  enterEditorReviewSession: (
    payload: EnterEditorReviewSessionPayload,
  ) => EditorReviewSession | null;
  clearEditorReviewSession: () => void;
  setScope: (scope: EditorReviewScope) => void;
  setActivePath: (activePath: string | null) => void;
  setPopoverMode: (mode: EditorChatPopoverMode) => void;
  togglePopover: () => void;
}

function validScope(scope: unknown): EditorReviewScope {
  return scope === "thisChat" || scope === "allGit" ? scope : "thisTurn";
}

function validPopoverMode(mode: unknown): EditorChatPopoverMode {
  return mode === "docked" || mode === "pill" || mode === "closed"
    ? mode
    : "floating";
}

function boundReviewFiles(
  files: readonly EditorReviewFile[],
): readonly EditorReviewFile[] {
  const deduped = new Map<string, EditorReviewFile>();
  for (const file of files) {
    if (!file?.resource?.rootId || !file.resource.relativePath) continue;
    const key = resourceKey(file.resource);
    if (!deduped.has(key) && deduped.size >= MAX_EDITOR_REVIEW_FILES) break;
    deduped.set(key, file);
  }
  return [...deduped.values()];
}

function syncReviewDomState(session: EditorReviewSession | null): void {
  if (typeof document !== "undefined") {
    if (session) {
      document.documentElement.dataset.editorReview = session.popoverMode;
    } else {
      delete document.documentElement.dataset.editorReview;
    }
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(EDITOR_REVIEW_CHANGE_EVENT));
  }
}

export function reviewFilesForScope(
  session: EditorReviewSession,
  scope: EditorReviewScope = session.scope,
): readonly EditorReviewFile[] {
  if (scope === "thisTurn") {
    return session.files
      .filter((file) => file.inTurn !== false)
      .slice(0, MAX_EDITOR_REVIEW_FILES);
  }
  return (session.chatFiles ?? session.files).slice(0, MAX_EDITOR_REVIEW_FILES);
}

export function findReviewFile(
  session: EditorReviewSession,
  resource: ResourceRef | null | undefined,
): EditorReviewFile | undefined {
  if (!resource) return undefined;
  const fromPrimary = session.files.find((file) =>
    sameResource(file.resource, resource),
  );
  if (fromPrimary) return fromPrimary;
  return session.chatFiles?.find((file) =>
    sameResource(file.resource, resource),
  );
}

export const useEditorReviewScopeStore = create<EditorReviewScopeStore>(
  (set, get) => ({
    session: null,
    lastExpandedPopoverMode: "floating",

    enterEditorReviewSession: (payload) => {
      const projectId = payload?.projectId?.trim();
      const chatId = payload?.chatId?.trim();
      if (!projectId || !chatId || !Array.isArray(payload.files)) return null;

      const rawTurn = Array.isArray(payload.turnFiles)
        ? payload.turnFiles
        : payload.files;
      const files = boundReviewFiles(rawTurn);
      const chatFiles = Array.isArray(payload.chatFiles)
        ? boundReviewFiles(payload.chatFiles)
        : undefined;
      const scope = validScope(payload.scope);
      const popoverMode = validPopoverMode(payload.popoverMode);
      const activePath =
        payload.activePath ??
        payload.activeResource?.relativePath ??
        files[0]?.resource.relativePath ??
        chatFiles?.[0]?.resource.relativePath ??
        null;

      const session: EditorReviewSession = {
        projectId,
        chatId,
        sessionId: payload.sessionId ?? null,
        turnId: payload.turnId ?? null,
        scope,
        files,
        ...(chatFiles ? { chatFiles } : {}),
        activePath,
        popoverMode,
      };
      set({
        session,
        lastExpandedPopoverMode:
          popoverMode === "docked" ? "docked" : "floating",
      });
      pinAgentChatOwner(chatId, chatId);
      syncReviewDomState(session);
      return session;
    },

    clearEditorReviewSession: () => {
      if (get().session === null) return;
      set({ session: null });
      syncReviewDomState(null);
    },

    setScope: (scope) => {
      const current = get().session;
      if (!current || current.scope === scope) return;
      const next: EditorReviewSession = { ...current, scope };
      set({ session: next });
      syncReviewDomState(next);
    },

    setActivePath: (activePath) => {
      const current = get().session;
      if (!current || current.activePath === activePath) return;
      set({ session: { ...current, activePath } });
    },

    setPopoverMode: (popoverMode) => {
      const current = get().session;
      if (!current || current.popoverMode === popoverMode) return;
      const next: EditorReviewSession = { ...current, popoverMode };
      set({
        session: next,
        ...(popoverMode === "floating" || popoverMode === "docked"
          ? { lastExpandedPopoverMode: popoverMode }
          : {}),
      });
      syncReviewDomState(next);
    },

    togglePopover: () => {
      const { session, lastExpandedPopoverMode, setPopoverMode } = get();
      if (!session) return;
      if (session.popoverMode === "closed" || session.popoverMode === "pill") {
        setPopoverMode(lastExpandedPopoverMode);
      } else {
        setPopoverMode("pill");
      }
    },
  }),
);

export function enterEditorReviewSession(
  payload: EnterEditorReviewSessionPayload,
): EditorReviewSession | null {
  return useEditorReviewScopeStore.getState().enterEditorReviewSession(payload);
}

export function clearEditorReviewSession(): void {
  useEditorReviewScopeStore.getState().clearEditorReviewSession();
}

export async function openReviewFileDiff(
  file: EditorReviewFile,
): Promise<void> {
  const store = useWorkbenchStore.getState();
  useEditorReviewScopeStore
    .getState()
    .setActivePath(file.resource.relativePath);
  if (file.diffRef) {
    await store.openDiff(file.resource, undefined, file.diffRef);
    const active = useWorkbenchStore
      .getState()
      .tabs.find((tab) => tab.id === useWorkbenchStore.getState().activeTabId);
    if (
      active?.kind === "diff" &&
      sameResource(active.resource, file.resource)
    ) {
      return;
    }
  }
  await useWorkbenchStore.getState().openDiff(file.resource, file.repository);
}

export async function openReviewInEditor(
  payload: EnterEditorReviewSessionPayload,
): Promise<EditorReviewSession | null> {
  const session = enterEditorReviewSession(payload);
  if (!session) return null;

  const store = useWorkbenchStore.getState();
  if (store.project?.id === session.projectId && !store.projectTransitioning) {
    store.setSidebarView("sourceControl");
    if (!useWorkbenchStore.getState().sidebarOpen) {
      useWorkbenchStore.setState({ sidebarOpen: true });
    }
    const scoped = reviewFilesForScope(session, session.scope);
    const all = session.chatFiles ?? session.files;
    const target =
      (payload.activeResource
        ? (findReviewFile(session, payload.activeResource) ??
          payload.files.find((file) =>
            sameResource(file.resource, payload.activeResource!),
          ) ?? { resource: payload.activeResource })
        : undefined) ??
      (session.activePath
        ? (scoped.find((f) => f.resource.relativePath === session.activePath) ??
          all.find((f) => f.resource.relativePath === session.activePath))
        : undefined) ??
      scoped[0] ??
      all[0];
    if (target) {
      await openReviewFileDiff(target);
    }
  }
  enterEditorModeFromChat(session.projectId, session.chatId);
  return session;
}
