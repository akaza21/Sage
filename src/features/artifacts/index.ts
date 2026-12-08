export {
  setArtifactOpenPreference,
  submitPromptToChat,
} from "./artifactStoreActions";
export type {
  ArtifactLiveQueryDetail,
  ArtifactLiveState,
} from "./artifactSync";
export { artifactsDesktop } from "./api/artifactsDesktop";
export type { ArtifactKind, ArtifactSummary } from "./types";
export {
  loadArtifactSurface,
  loadArtifactSync,
  loadMermaidEngine,
} from "./featureLoaders";
