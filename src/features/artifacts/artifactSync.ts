import { useWorkbenchStore } from "../../app/store";
import { openAgentPaneView } from "../../workbench/agentPaneViewOpen";
import { useChatArtifactsStore } from "../../workbench/chatArtifactsStore";
import {
  setArtifactOpenPreference,
  setChatArtifacts,
  upsertChatArtifact,
} from "./artifactStoreActions";
import { artifactsDesktop } from "./artifactsDesktop";

let activeListenerPromise: Promise<() => void> | null = null;
let listenerRefCount = 0;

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
    activeListenerPromise = artifactsDesktop.subscribeArtifactUpdates(
      (event) => {
        const workbench = useWorkbenchStore.getState();
        if (workbench.project?.id !== event.artifact.projectId) return;
        upsertChatArtifact(event.artifact);
        const shouldOpen =
          event.open && useChatArtifactsStore.getState().autoOpenArtifacts;
        if (shouldOpen) {
          openAgentPaneView(
            {
              chatId: event.artifact.chatId,
              kind: "artifact",
              title: event.artifact.title,
              source: event.artifact.id,
            },
            event.artifact.id,
          );
        }
      },
    );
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
