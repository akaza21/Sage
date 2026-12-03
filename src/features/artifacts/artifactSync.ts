import { useWorkbenchStore } from "../../app/store";
import { isRecord } from "../../domain/guards";
import { listenNative } from "../../ports/desktopRuntime";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { openAgentPaneView } from "../../workbench/agentPaneViewOpen";
import {
  closeAgentPaneView,
  useAgentPaneViews,
} from "../../workbench/agentPaneViews";
import { useChatArtifactsStore } from "../../workbench/chatArtifactsStore";
import type {
  ArtifactLiveQueryDetail,
  ArtifactLiveState,
} from "./artifactLiveTypes";
import {
  setArtifactOpenPreference,
  setChatArtifacts,
  upsertChatArtifact,
} from "./artifactStoreActions";
import { artifactsDesktop } from "./artifactsDesktop";
import {
  parseArtifactSummary,
  type ArtifactKind,
  type ArtifactSummary,
} from "./types";

const ARTIFACT_UPDATED_EVENT = "artifact-updated-v1";
const ARTIFACT_STREAM_EVENT = "artifact-stream-v1";
const LIVE_EVENT = "sage:artifact-live";
const LIVE_QUERY_EVENT = "sage:artifact-live-query";
const MAX_LIVE_ENTRIES = 16;
const SETTLED_CARET_MS = 2600;
const STREAM_STALE_MS = 12000;

let activeListenerPromise: Promise<() => void> | null = null;
let listenerRefCount = 0;

const liveByKey = new Map<string, ArtifactLiveState>();
const clearTimers = new Map<string, ReturnType<typeof setTimeout>>();

function liveKey(chatId: string, artifactId: string): string {
  return `${chatId}\u0000${artifactId}`;
}

function isKind(value: unknown): value is ArtifactKind {
  return value === "markdown" || value === "diagram" || value === "html";
}

function optionalString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0
    ? value.trim()
    : null;
}

function optionalOffset(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0
    ? value
    : null;
}

function dispatchLive(state: ArtifactLiveState): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(LIVE_EVENT, { detail: state }));
}

function scheduleClear(key: string, delayMs: number): void {
  const existing = clearTimers.get(key);
  if (existing !== undefined) clearTimeout(existing);
  clearTimers.set(
    key,
    setTimeout(() => {
      clearTimers.delete(key);
      const current = liveByKey.get(key);
      if (!current) return;
      const settled: ArtifactLiveState = {
        ...current,
        streaming: false,
        activeBlockText: null,
        activeSectionOffset: null,
      };
      liveByKey.delete(key);
      dispatchLive(settled);
    }, delayMs),
  );
}

function publishLive(state: ArtifactLiveState, ttlMs: number): void {
  const key = liveKey(state.chatId, state.artifactId);
  if (!liveByKey.has(key) && liveByKey.size >= MAX_LIVE_ENTRIES) {
    const oldest = liveByKey.keys().next().value;
    if (oldest !== undefined) {
      liveByKey.delete(oldest);
      const timer = clearTimers.get(oldest);
      if (timer !== undefined) clearTimeout(timer);
      clearTimers.delete(oldest);
    }
  }
  liveByKey.set(key, state);
  scheduleClear(key, ttlMs);
  dispatchLive(state);
}

function reconcileSyntheticStream(artifact: ArtifactSummary): void {
  const chatItems =
    useChatArtifactsStore.getState().artifactsByChat[artifact.chatId] ?? [];
  const synthetic = chatItems.filter((item) => item.id.startsWith("stream:"));
  if (synthetic.length === 0) return;
  const remaining = chatItems.filter((item) => !item.id.startsWith("stream:"));
  setChatArtifacts(artifact.chatId, remaining);
  const views = useAgentPaneViews.getState().views;
  for (const item of synthetic) {
    const key = liveKey(artifact.chatId, item.id);
    liveByKey.delete(key);
    const timer = clearTimers.get(key);
    if (timer !== undefined) clearTimeout(timer);
    clearTimers.delete(key);
    const viewId = `${artifact.chatId}\u0000artifact\u0000${item.id}`;
    if (views.some((view) => view.id === viewId)) {
      closeAgentPaneView(viewId);
    }
  }
}

function handleQueryEvent(event: Event): void {
  const detail = (event as CustomEvent<ArtifactLiveQueryDetail>).detail;
  if (!detail || typeof detail.chatId !== "string") return;
  detail.snapshot =
    liveByKey.get(liveKey(detail.chatId, detail.artifactId)) ?? null;
}

function handleUpdatedPayload(raw: unknown): void {
  if (!isRecord(raw)) return;
  const artifact = parseArtifactSummary(raw.artifact);
  if (
    !artifact ||
    typeof raw.open !== "boolean" ||
    typeof raw.isNew !== "boolean"
  ) {
    return;
  }
  const workbench = useWorkbenchStore.getState();
  if (workbench.project?.id !== artifact.projectId) return;
  if (raw.isNew) reconcileSyntheticStream(artifact);
  upsertChatArtifact(artifact);

  const harnessLabel = optionalString(raw.harnessLabel);
  const activeBlockText = optionalString(raw.activeBlockText);
  const activeSectionOffset = optionalOffset(raw.activeSectionOffset);
  const streaming = Boolean(raw.streaming);
  if (harnessLabel || activeBlockText || streaming) {
    publishLive(
      {
        projectId: artifact.projectId,
        chatId: artifact.chatId,
        artifactId: artifact.id,
        title: artifact.title,
        kind: artifact.kind,
        summary: artifact.summary,
        content: null,
        harnessLabel: harnessLabel ?? "Agent",
        activeBlockText,
        activeSectionOffset,
        streaming,
        updatedAt: Date.now(),
      },
      streaming ? STREAM_STALE_MS : SETTLED_CARET_MS,
    );
  }

  const shouldOpen =
    raw.open && useChatArtifactsStore.getState().autoOpenArtifacts;
  if (shouldOpen) {
    openAgentPaneView(
      {
        chatId: artifact.chatId,
        kind: "artifact",
        title: artifact.title,
        source: artifact.id,
      },
      artifact.id,
    );
  }
}

function handleStreamPayload(raw: unknown): void {
  if (!isRecord(raw)) return;
  if (
    typeof raw.projectId !== "string" ||
    typeof raw.chatId !== "string" ||
    typeof raw.artifactId !== "string" ||
    typeof raw.content !== "string"
  ) {
    return;
  }
  const workbench = useWorkbenchStore.getState();
  if (workbench.project?.id !== raw.projectId) return;

  const title = optionalString(raw.title) ?? "Untitled Artifact";
  const kind: ArtifactKind = isKind(raw.kind) ? raw.kind : "markdown";
  const summary = optionalString(raw.summary) ?? "Writing…";
  const harnessLabel = optionalString(raw.harnessLabel) ?? "Agent";
  const now = Date.now();

  const existing = useChatArtifactsStore
    .getState()
    .artifactsByChat[raw.chatId]?.find((item) => item.id === raw.artifactId);
  if (!existing) {
    upsertChatArtifact({
      id: raw.artifactId,
      projectId: raw.projectId,
      chatId: raw.chatId,
      turnId: null,
      title,
      kind,
      summary,
      actionable: false,
      version: 1,
      unresolvedAnnotationCount: 0,
      resolvedAnnotationCount: 0,
      createdAt: now,
      updatedAt: now,
      filePath: null,
    });
  }

  publishLive(
    {
      projectId: raw.projectId,
      chatId: raw.chatId,
      artifactId: raw.artifactId,
      toolCallId:
        typeof raw.toolCallId === "string" ? raw.toolCallId : undefined,
      title,
      kind,
      summary,
      content: raw.content,
      harnessLabel,
      activeBlockText: optionalString(raw.activeBlockText),
      activeSectionOffset: optionalOffset(raw.activeSectionOffset),
      streaming: raw.streaming !== false,
      updatedAt: now,
    },
    STREAM_STALE_MS,
  );

  const open = raw.open !== false;
  if (open && useChatArtifactsStore.getState().autoOpenArtifacts) {
    openAgentPaneView(
      {
        chatId: raw.chatId,
        kind: "artifact",
        title: existing?.title ?? title,
        source: raw.artifactId,
      },
      raw.artifactId,
    );
  }
}

async function subscribeNativeArtifactEvents(): Promise<() => void> {
  if (typeof window !== "undefined") {
    window.addEventListener(LIVE_QUERY_EVENT, handleQueryEvent);
  }
  if (!isTauriRuntime()) {
    return () => {
      if (typeof window !== "undefined") {
        window.removeEventListener(LIVE_QUERY_EVENT, handleQueryEvent);
      }
    };
  }
  const [unlistenUpdated, unlistenStream] = await Promise.all([
    listenNative<unknown>(ARTIFACT_UPDATED_EVENT, (event) =>
      handleUpdatedPayload(event.payload),
    ),
    listenNative<unknown>(ARTIFACT_STREAM_EVENT, (event) =>
      handleStreamPayload(event.payload),
    ),
  ]);
  return () => {
    unlistenUpdated();
    unlistenStream();
    if (typeof window !== "undefined") {
      window.removeEventListener(LIVE_QUERY_EVENT, handleQueryEvent);
    }
    for (const timer of clearTimers.values()) clearTimeout(timer);
    clearTimers.clear();
    liveByKey.clear();
  };
}

export async function syncArtifactsForChat(
  projectId: string | null | undefined,
  chatId: string | null | undefined,
): Promise<void> {
  if (!projectId || !chatId) return;
  try {
    const store = useChatArtifactsStore.getState();
    const listPromise = artifactsDesktop.listChatArtifacts(projectId, chatId);
    const prefPromise = store.preferencesLoaded
      ? null
      : artifactsDesktop.getArtifactPreferences();
    const [items, prefs] = await Promise.all([listPromise, prefPromise]);
    if (useWorkbenchStore.getState().project?.id !== projectId) return;
    setChatArtifacts(chatId, items);
    if (prefs) {
      setArtifactOpenPreference(prefs.autoOpenArtifacts, true);
    }
  } catch {
    // Non-fatal in web-only or uninitialized environments.
  }
}

export function retainArtifactEventSync(): () => void {
  listenerRefCount += 1;
  if (!activeListenerPromise) {
    activeListenerPromise = subscribeNativeArtifactEvents();
  }

  let released = false;
  return () => {
    if (released) return;
    released = true;
    listenerRefCount = Math.max(0, listenerRefCount - 1);
    if (listenerRefCount === 0 && activeListenerPromise) {
      const cleanup = activeListenerPromise;
      activeListenerPromise = null;
      void cleanup
        .then((unlisten) => {
          if (typeof unlisten === "function") unlisten();
        })
        .catch(() => {});
    }
  };
}
