import { createContext } from "react";
import { create } from "zustand";
import type { ArtifactSummary } from "../../domain/projectNameOption";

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

export type CanvasSurfaceOptions = {
  readOnly?: boolean;
  hostHeader?: boolean;
};

export type AgentTool = "changes" | "terminal" | "files" | "sideChat";

export type AgentToolLaunch = {
  tool: Exclude<AgentTool, "terminal">;
  chatId: string;
  focus: HTMLElement | null;
  seq: number;
};

export type AgentLaunch =
  AgentToolLaunch | (Omit<AgentToolLaunch, "tool"> & { tool: "sessionImport" });

export type AgentToolRequest = {
  tool: "changes" | "files";
  projectId: string;
  chatId: string;
  generation: number;
};

export const AgentToolsContext = createContext<{
  launch: (tool: AgentTool | "sessionImport", chatId?: string) => void;
  chatAvailable: boolean;
  terminalAvailable: boolean;
}>({
  launch: () => undefined,
  chatAvailable: false,
  terminalAvailable: false,
});
