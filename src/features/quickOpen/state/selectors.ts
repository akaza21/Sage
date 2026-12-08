import { useWorkbenchStore } from "../../../app/store";
import type { ResourceRef } from "../../../domain/resource";

export function readActiveQuickOpenFile(): ResourceRef | undefined {
  const { tabs, activeTabId } = useWorkbenchStore.getState();
  const tab = tabs.find((item) => item.id === activeTabId);
  return tab?.kind === "file" ? tab.resource : undefined;
}

export function subscribeRecentQuickOpenFiles(
  onFile: (projectId: string, resource: ResourceRef) => void,
): () => void {
  const note = () => {
    const { project, tabs, activeTabId } = useWorkbenchStore.getState();
    const tab = tabs.find((item) => item.id === activeTabId);
    if (project && tab?.kind === "file" && tab.resource) {
      onFile(project.id, tab.resource);
    }
  };
  note();
  return useWorkbenchStore.subscribe((state, previous) => {
    if (state.activeTabId !== previous.activeTabId) note();
  });
}

export function readPaletteContext() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    tabs: s.tabs,
    activeTabId: s.activeTabId,
    activeEditor: s.activeEditor,
    repositories: s.repositories,
  };
}

export function useQuickOpenProject() {
  const project = useWorkbenchStore((s) => s.project);
  const epoch = useWorkbenchStore((s) => s.nativeTransitionEpoch);
  useWorkbenchStore((s) => s.activeTabId);
  return { project, epoch };
}

export const openQuickOpenFile = (
  ...args: Parameters<ReturnType<typeof useWorkbenchStore.getState>["openFile"]>
) => useWorkbenchStore.getState().openFile(...args);

export const openQuickOpenFileLocation = (
  ...args: Parameters<
    ReturnType<typeof useWorkbenchStore.getState>["openFileLocation"]
  >
) => useWorkbenchStore.getState().openFileLocation(...args);
