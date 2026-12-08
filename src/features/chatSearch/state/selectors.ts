import { useWorkbenchStore } from "../../../app/store";

export function readChatSearchSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    projects: s.projects,
    unscopedChats: s.unscopedChats,
    tabs: s.tabs,
    archivedChats: s.archivedChats,
    projectGeneration: s.projectGeneration,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
  };
}

export function subscribeChatSearchScope(
  listener: (state: ReturnType<typeof readChatSearchSnapshot>) => void,
) {
  return useWorkbenchStore.subscribe((s) =>
    listener({
      project: s.project,
      projects: s.projects,
      unscopedChats: s.unscopedChats,
      tabs: s.tabs,
      archivedChats: s.archivedChats,
      projectGeneration: s.projectGeneration,
      nativeTransitionEpoch: s.nativeTransitionEpoch,
      projectTransitioning: s.projectTransitioning,
    }),
  );
}
