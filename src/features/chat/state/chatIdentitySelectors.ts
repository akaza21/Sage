import { useWorkbenchStore } from "../../../app/store";
import type { ProjectTransitionResult } from "../../../domain/project";
import { currentProjectLayout, nextProjectGeneration } from "../../project";
import {
  commitIdentityChatResult,
  createChatTransitionContext,
} from "./chatTransitions";

export async function runChatIdentityTransition(spec: {
  failedMessage: string;
  invoke: (
    layout: NonNullable<ReturnType<typeof currentProjectLayout>>,
    expectedTransitionEpoch: number,
  ) => Promise<ProjectTransitionResult>;
}): Promise<{ committed: boolean; error: string | null }> {
  const { setState: set, getState: get } = useWorkbenchStore;
  const layout = currentProjectLayout(get());
  if (!layout || get().projectTransitioning) {
    return {
      committed: false,
      error: "Wait for the current project operation.",
    };
  }
  const context = createChatTransitionContext(set, get);
  set({ projectTransitioning: true, error: null });
  const committed = await commitIdentityChatResult({
    set,
    get,
    applyProjection: context.applyProjection,
    loadAuthoritativeProjection: context.loadAuthoritativeProjection,
    failedMessage: spec.failedMessage,
    invoke: () => spec.invoke(layout, get().nativeTransitionEpoch),
  });
  if (committed) return { committed: true, error: null };
  const reason = get().error;
  set({ error: null });
  return { committed: false, error: reason };
}

export async function applySideChatSnapshotProjection(
  snapshot: Parameters<
    ReturnType<typeof createChatTransitionContext>["applyProjection"]
  >[0],
) {
  const { setState: set, getState: get } = useWorkbenchStore;
  const context = createChatTransitionContext(set, get);
  const generation = nextProjectGeneration(get().projectGeneration);
  set({ projectGeneration: generation });
  await context.applyProjection(snapshot, generation);
}
