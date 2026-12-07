export type { GitDecorationBadge } from "./GitDecorationsView";
export type { GitDecoration } from "./gitDecorations";
export {
  resourceHasGitMark,
  useGitDecorationsUi,
  useRootGitDecorations,
} from "./gitDecorationsGate";
export type { RepositoryMutationError } from "./state/repositoryMutationSlice";
export { useGitStatus } from "./state/selectors";
