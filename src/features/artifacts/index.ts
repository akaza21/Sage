export { submitPromptToChat } from "./artifactActions";
export type {
  ArtifactLiveQueryDetail,
  ArtifactLiveState,
} from "./artifactSync";
export { setArtifactOpenPreference } from "./artifactStoreActions";
export { artifactsDesktop } from "./api/artifactsDesktop";
export type { ArtifactKind, ArtifactSummary } from "./types";
export {
  loadArtifactSurface,
  loadArtifactSync,
  loadMermaidEngine,
} from "./featureLoaders";
