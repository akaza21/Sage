import { create } from "zustand";

import type { AgentDiffRef } from "../../../domain/agentDiff";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { RepositoryRef } from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import { enterEditorModeFromChat } from "./agentReturnAnchor";
import { registerEditorReviewReturnBridge } from "../../../shared/state/workbenchWindowMode";
import { pinAgentChatOwner } from "../../../shared/state/agentChatOwner";
import {
  dispatchOpenDiff,
  dispatchSetSidebarView,
  readActiveTabId,
  readOpenProjectId,
  readProjectTransitioning,
  readWorkbenchTabs,
  setWorkbenchSidebarOpen,
} from "../../../app/workbenchReads";
import { readChatWorkbenchSnapshot } from "./chatActionSelectors";

export const MAX_EDITOR_REVIEW_FILES = 300;
const EDITOR_REVIEW_CHANGE_EVENT = "sage:editor-review-change";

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

type EditorReviewOrigin = "changes" | "artifact" | "folder";

export interface EditorReviewSession {
  projectId: string;
  chatId: string;
  sessionId: string | null;
  turnId: string | null;
  scope: EditorReviewScope;
  origin?: EditorReviewOrigin;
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
  origin?: EditorReviewOrigin;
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

const validScope = (s: unknown): EditorReviewScope =>
  s === "thisChat" || s === "allGit" ? s : "thisTurn";

const validPopoverMode = (m: unknown): EditorChatPopoverMode =>
  m === "docked" || m === "pill" || m === "closed" ? m : "floating";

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
    if (session)
      document.documentElement.dataset.editorReview = session.popoverMode;
    else delete document.documentElement.dataset.editorReview;
  }
  if (typeof window !== "undefined")
    window.dispatchEvent(new Event(EDITOR_REVIEW_CHANGE_EVENT));
}

export const reviewFilesForScope = (
  session: EditorReviewSession,
  scope: EditorReviewScope = session.scope,
): readonly EditorReviewFile[] =>
  (scope === "thisTurn"
    ? session.files.filter((f) => f.inTurn !== false)
    : (session.chatFiles ?? session.files)
  ).slice(0, MAX_EDITOR_REVIEW_FILES);

export const findReviewFile = (
  session: EditorReviewSession,
  resource: ResourceRef | null | undefined,
): EditorReviewFile | undefined =>
  resource
    ? (session.files.find((f) => sameResource(f.resource, resource)) ??
      session.chatFiles?.find((f) => sameResource(f.resource, resource)))
    : undefined;

export const useEditorReviewScopeStore = create<EditorReviewScopeStore>(
  (set, get) => {
    const apply = (
      session: EditorReviewSession | null,
      lastExpandedPopoverMode?: "floating" | "docked",
    ) => {
      set(
        lastExpandedPopoverMode
          ? { session, lastExpandedPopoverMode }
          : { session },
      );
      syncReviewDomState(session);
    };

    return {
      session: null,
      lastExpandedPopoverMode: "floating",

      enterEditorReviewSession: (payload) => {
        const projectId = payload?.projectId?.trim();
        const chatId = payload?.chatId?.trim();
        if (!projectId || !chatId || !Array.isArray(payload.files)) return null;

        const files = boundReviewFiles(
          Array.isArray(payload.turnFiles) ? payload.turnFiles : payload.files,
        );
        const chatFiles = Array.isArray(payload.chatFiles)
          ? boundReviewFiles(payload.chatFiles)
          : undefined;
        const popoverMode = validPopoverMode(payload.popoverMode);
        const session: EditorReviewSession = {
          projectId,
          chatId,
          sessionId: payload.sessionId ?? null,
          turnId: payload.turnId ?? null,
          scope: validScope(payload.scope),
          origin: payload.origin,
          files,
          chatFiles,
          activePath:
            payload.activePath ??
            payload.activeResource?.relativePath ??
            (files[0] ?? chatFiles?.[0])?.resource.relativePath ??
            null,
          popoverMode,
        };
        apply(
          session,
          popoverMode === "floating" || popoverMode === "docked"
            ? popoverMode
            : undefined,
        );
        pinAgentChatOwner(chatId, chatId);
        return session;
      },

      clearEditorReviewSession: () => {
        if (get().session) apply(null);
      },

      setScope: (scope) => {
        const cur = get().session;
        if (cur && cur.scope !== scope) apply({ ...cur, scope });
      },

      setActivePath: (activePath) => {
        const cur = get().session;
        if (cur && cur.activePath !== activePath)
          set({ session: { ...cur, activePath } });
      },

      setPopoverMode: (popoverMode) => {
        const cur = get().session;
        if (!cur || cur.popoverMode === popoverMode) return;
        apply(
          { ...cur, popoverMode },
          popoverMode === "floating" || popoverMode === "docked"
            ? popoverMode
            : undefined,
        );
      },

      togglePopover: () => {
        const { session, lastExpandedPopoverMode, setPopoverMode } = get();
        if (!session) return;
        setPopoverMode(
          session.popoverMode === "closed" || session.popoverMode === "pill"
            ? lastExpandedPopoverMode
            : "pill",
        );
      },
    };
  },
);

export function enterEditorReviewSession(
  payload: EnterEditorReviewSessionPayload,
): EditorReviewSession | null {
  return useEditorReviewScopeStore.getState().enterEditorReviewSession(payload);
}

export function clearEditorReviewSession(): void {
  useEditorReviewScopeStore.getState().clearEditorReviewSession();
}

registerEditorReviewReturnBridge({
  readChatId: (projectId) => {
    const session = useEditorReviewScopeStore.getState().session;
    if (!session) return null;
    if (projectId && session.projectId !== projectId) return null;
    return session.chatId;
  },
  clear: clearEditorReviewSession,
  notifyActiveResource: (chatId, resource) => {
    const store = useEditorReviewScopeStore.getState();
    const session = store.session;
    if (!session || session.chatId !== chatId) return;
    if (findReviewFile(session, resource)) {
      store.setActivePath(resource.relativePath);
    }
  },
});

export async function openReviewFileDiff(
  file: EditorReviewFile,
): Promise<void> {
  useEditorReviewScopeStore
    .getState()
    .setActivePath(file.resource.relativePath);
  if (file.diffRef) {
    await dispatchOpenDiff(file.resource, undefined, file.diffRef);
    const tabs = readWorkbenchTabs();
    const activeTabId = readActiveTabId();
    const active = tabs.find((t) => t.id === activeTabId);
    if (active?.kind === "diff" && sameResource(active.resource, file.resource))
      return;
  }
  await dispatchOpenDiff(file.resource, file.repository);
}

export async function openReviewInEditor(
  payload: EnterEditorReviewSessionPayload,
): Promise<EditorReviewSession | null> {
  const session = enterEditorReviewSession(payload);
  if (!session) return null;
  if (
    readOpenProjectId() === session.projectId &&
    !readProjectTransitioning()
  ) {
    dispatchSetSidebarView("sourceControl");
    if (!readChatWorkbenchSnapshot().sidebarOpen) setWorkbenchSidebarOpen(true);
    const scoped = reviewFilesForScope(session, session.scope);
    const all = session.chatFiles ?? session.files;
    const ar = payload.activeResource;
    const target =
      (ar
        ? (findReviewFile(session, ar) ??
          payload.files.find((f) => sameResource(f.resource, ar)) ?? {
            resource: ar,
          })
        : undefined) ??
      (session.activePath
        ? (scoped.find((f) => f.resource.relativePath === session.activePath) ??
          all.find((f) => f.resource.relativePath === session.activePath))
        : undefined) ??
      scoped[0] ??
      all[0];
    if (target) await openReviewFileDiff(target);
  }
  enterEditorModeFromChat(session.projectId, session.chatId);
  return session;
}
