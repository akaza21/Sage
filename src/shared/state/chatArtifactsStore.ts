import { useEffect } from "react";
import { create } from "zustand";
import type { ArtifactSummary } from "../../features/artifacts/types";

const EMPTY_ARTIFACTS: readonly ArtifactSummary[] = [];

interface ChatArtifactsState {
  artifactsByChat: Record<string, readonly ArtifactSummary[]>;
  autoOpenArtifacts: boolean;
  preferencesLoaded: boolean;
}

export const useChatArtifactsStore = create<ChatArtifactsState>(() => ({
  artifactsByChat: {},
  autoOpenArtifacts: true,
  preferencesLoaded: false,
}));

export function useChatArtifacts(
  chatId: string | null | undefined,
): readonly ArtifactSummary[] {
  return useChatArtifactsStore((state) =>
    chatId
      ? (state.artifactsByChat[chatId] ?? EMPTY_ARTIFACTS)
      : EMPTY_ARTIFACTS,
  );
}

export function useArtifactSummary(
  chatId: string | null | undefined,
  artifactId: string | null | undefined,
): ArtifactSummary | null {
  return useChatArtifactsStore((state) => {
    if (!chatId || !artifactId) return null;
    return (
      state.artifactsByChat[chatId]?.find((item) => item.id === artifactId) ??
      null
    );
  });
}

export function useArtifactSync(
  projectId: string | null | undefined,
  chatId: string | null | undefined,
): void {
  useEffect(() => {
    if (!projectId || !chatId) return;
    let disposed = false;
    let release = () => {};
    void import("../../features/artifacts/artifactSync").then(
      ({ retainArtifactEventSync, syncArtifactsForChat }) => {
        if (disposed) return;
        release = retainArtifactEventSync();
        void syncArtifactsForChat(projectId, chatId);
      },
    );
    return () => {
      disposed = true;
      release();
    };
  }, [projectId, chatId]);
}
