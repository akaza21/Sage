import type { ArtifactKind } from "./types";

export interface ArtifactLiveState {
  projectId: string;
  chatId: string;
  artifactId: string;
  toolCallId?: string;
  title?: string | null;
  kind?: ArtifactKind | null;
  summary?: string | null;
  content?: string | null;
  harnessLabel: string;
  activeBlockText: string | null;
  activeSectionOffset: number | null;
  streaming: boolean;
  updatedAt: number;
}

export interface ArtifactLiveQueryDetail {
  chatId: string;
  artifactId: string;
  snapshot: ArtifactLiveState | null;
}
