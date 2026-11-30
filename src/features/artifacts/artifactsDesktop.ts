import { listenNative } from "../../ports/desktopRuntime";
import { isTauriRuntime, invokeNative } from "../../ports/nativeInvoke";
import {
  MAX_ARTIFACTS_PER_CHAT,
  parseArtifactAnnotation,
  parseArtifactPreferences,
  parseArtifactRecord,
  parseArtifactSummary,
  parseArtifactUpdatedEvent,
  type ArtifactAnnotation,
  type ArtifactPreferences,
  type ArtifactRecord,
  type ArtifactSummary,
  type ArtifactUpdatedEventV1,
} from "./types";

export const ARTIFACT_UPDATED_EVENT = "artifact-updated-v1";

export const artifactsDesktop = {
  async listChatArtifacts(
    projectId: string,
    chatId: string,
  ): Promise<readonly ArtifactSummary[]> {
    if (!isTauriRuntime()) return [];
    const raw = await invokeNative<unknown>("list_chat_artifacts", {
      request: { projectId, chatId },
    });
    if (!Array.isArray(raw)) {
      throw new Error("Invalid artifact list returned by host.");
    }
    return raw
      .slice(0, MAX_ARTIFACTS_PER_CHAT)
      .map(parseArtifactSummary)
      .filter((item): item is ArtifactSummary => item !== null);
  },

  async readChatArtifact(
    projectId: string,
    chatId: string,
    artifactId: string,
    version?: number,
  ): Promise<ArtifactRecord> {
    const parsed = parseArtifactRecord(
      await invokeNative<unknown>("read_chat_artifact", {
        request: {
          projectId,
          chatId,
          artifactId,
          ...(version !== undefined ? { version } : {}),
        },
      }),
    );
    if (!parsed) throw new Error("Artifact payload failed validation.");
    return parsed;
  },

  async createArtifactAnnotation(request: {
    projectId: string;
    chatId: string;
    artifactId: string;
    version?: number;
    quote: string;
    anchor: string;
    comment: string;
  }): Promise<ArtifactAnnotation> {
    const raw = await invokeNative<unknown>("create_artifact_annotation", {
      request,
    });
    const parsed = parseArtifactAnnotation(raw);
    if (!parsed) throw new Error("Saved annotation failed validation.");
    return parsed;
  },

  async resolveArtifactAnnotation(request: {
    projectId: string;
    chatId: string;
    artifactId: string;
    annotationId: string;
    resolved: boolean;
  }): Promise<boolean> {
    return invokeNative<boolean>("resolve_artifact_annotation", { request });
  },

  async deleteArtifactAnnotation(request: {
    projectId: string;
    chatId: string;
    artifactId: string;
    annotationId: string;
  }): Promise<boolean> {
    return invokeNative<boolean>("delete_artifact_annotation", { request });
  },

  async getArtifactPreferences(): Promise<ArtifactPreferences> {
    if (!isTauriRuntime()) return { autoOpenArtifacts: true };
    const raw = await invokeNative<unknown>("get_artifact_preferences");
    return parseArtifactPreferences(raw) ?? { autoOpenArtifacts: true };
  },

  async setArtifactPreferences(
    preferences: ArtifactPreferences,
  ): Promise<ArtifactPreferences> {
    const raw = await invokeNative<unknown>("set_artifact_preferences", {
      preferences,
    });
    return parseArtifactPreferences(raw) ?? preferences;
  },

  async subscribeArtifactUpdates(
    onEvent: (event: ArtifactUpdatedEventV1) => void,
  ): Promise<() => void> {
    if (!isTauriRuntime()) return () => undefined;
    return listenNative<unknown>(ARTIFACT_UPDATED_EVENT, (event) => {
      const parsed = parseArtifactUpdatedEvent(event.payload);
      if (parsed) onEvent(parsed);
    });
  },
};
