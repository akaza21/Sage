import type { FileDiff } from "./editor";
import type { ResourceRef } from "./resourceIdentity";

export interface RepositoryRef {
  rootId: string;
  relativePath: string;
}

export interface DiscoverProjectRepositoriesRequest {
  projectId: string;
  projectGeneration: number;
  expectedTransitionEpoch: number;
}

export interface ResolveResourceRepositoryRequest {
  projectId: string;
  projectGeneration: number;
  expectedTransitionEpoch: number;
  resource: ResourceRef;
}

export interface ResolveResourceRepositoryResult {
  projectId: string;
  transitionEpoch: number;
  repository: RepositoryRef | null;
}

/** One row of a folder-of-repositories list. */
export interface RepositorySummary {
  ref: RepositoryRef;
  state: "repository" | "unavailable";
  branch: string | null;
  changeCount: number;
  changesOverflowed: boolean;
  message: string | null;
}

export interface DiscoverProjectRepositoriesResult {
  projectId: string;
  transitionEpoch: number;
  refs: RepositoryRef[];
  /**
   * Branch and change count for repositories found directly inside a root
   * that is outside any Git work tree; absent from older backends.
   */
  summaries?: RepositorySummary[];
  truncated: boolean;
}

export interface NestedRepositoryStatusRequest {
  projectId: string;
  projectGeneration: number;
  expectedTransitionEpoch: number;
  ref: RepositoryRef;
}

export interface NestedRepositoryStatusResult {
  projectId: string;
  transitionEpoch: number;
  ref: RepositoryRef;
  status: RootRepositoryStatus;
}

export interface NestedRepositoryFileDiffRequest {
  projectId: string;
  projectGeneration: number;
  expectedTransitionEpoch: number;
  ref: RepositoryRef;
  resource: ResourceRef;
}

export interface NestedRepositoryFileDiffResult {
  projectId: string;
  transitionEpoch: number;
  diff: FileDiff;
}

export type GitFileState =
  | "unchanged"
  | "modified"
  | "typeChanged"
  | "added"
  | "deleted"
  | "renamed"
  | "copied"
  | "conflicted"
  | "untracked"
  | "unknown";

export interface FileChange {
  resource: ResourceRef;
  originalResource?: ResourceRef | null;
  indexStatus: GitFileState;
  worktreeStatus: GitFileState;
  additions: number | null;
  deletions: number | null;
  blobHash?: string | null;
}

type RepositoryRootState = "repository" | "notRepository" | "unavailable";

export interface GitRecentCommit {
  sha: string;
  subject: string;
}

export interface RootRepositoryStatus {
  rootId: string;
  state: RepositoryRootState;
  branch: string | null;
  /** Native-proven tracking ref for the current branch; absent for old snapshots. */
  upstream?: string | null;
  ahead?: number;
  behind?: number;
  branches?: string[];
  branchesTruncated?: boolean;
  recentCommits?: GitRecentCommit[];
  recentCommitsTruncated?: boolean;
  remotes?: string[];
  remotesTruncated?: boolean;
  mergeInProgress?: boolean;
  rebaseInProgress?: boolean;
  cherryPickInProgress?: boolean;
  revertInProgress?: boolean;
  changes: FileChange[];
  truncated: boolean;
  /** More changes exist than `changes` lists; absent for old snapshots. */
  changesOverflowed?: boolean;
  elapsedMs: number;
  message: string | null;
}

export interface ProjectRepositoryStatus {
  roots: RootRepositoryStatus[];
  truncated: boolean;
  elapsedMs: number;
}

export type GitFileMutationAction =
  "stage" | "unstage" | "discard" | "keepOurs" | "keepTheirs";

export interface GitFileMutationRequest {
  projectId: string;
  resource: ResourceRef;
  action: GitFileMutationAction;
  discardConfirmed: boolean;
}

export interface GitPathsMutationRequest {
  projectId: string;
  resources: ResourceRef[];
  discardConfirmed: boolean;
}

type GitFileMutationErrorKind = "effectUnknown";

interface GitFileMutationError {
  kind: GitFileMutationErrorKind;
  message: string;
}

export interface GitFileMutationResult {
  projectId: string;
  transitionEpoch: number;
  repositories: ProjectRepositoryStatus;
  error: GitFileMutationError | null;
}

export interface GitRepositoryCommitRequest {
  projectId: string;
  rootId: string;
  message: string;
}

export interface GitRepositoryCommitResult {
  projectId: string;
  rootId: string;
  transitionEpoch: number;
  repositories: ProjectRepositoryStatus;
  error: GitFileMutationError | null;
}

export interface GitRepositoryCheckoutRequest {
  projectId: string;
  rootId: string;
  branch: string;
}

export interface GitRepositoryBranchRenameRequest {
  projectId: string;
  rootId: string;
  from: string;
  to: string;
}

export interface GitRepositoryCheckoutResult {
  projectId: string;
  rootId: string;
  transitionEpoch: number;
  repositories: ProjectRepositoryStatus;
  error: GitFileMutationError | null;
}

export interface GitRepositoryRebaseContinueRequest {
  projectId: string;
  rootId: string;
}

export type GitRepositoryRebaseContinueResult = GitRepositoryCheckoutResult;

export interface GitRepositoryCherryPickContinueRequest {
  projectId: string;
  rootId: string;
}

export type GitRepositoryCherryPickContinueResult = GitRepositoryCheckoutResult;

export interface GitRepositoryRevertContinueRequest {
  projectId: string;
  rootId: string;
}

export interface GitRepositorySequenceAbortRequest {
  projectId: string;
  rootId: string;
}

export type GitRepositoryRevertContinueResult = GitRepositoryCheckoutResult;

export interface GitRepositoryRemoteTransportRequest {
  projectId: string;
  rootId: string;
  remote: string;
}

export type GitRepositoryRemoteTransportResult = GitRepositoryCheckoutResult;

export interface GitRepositoryPullRequest {
  projectId: string;
  rootId: string;
}

export type GitRepositoryPullResult = GitRepositoryCheckoutResult;

export type GitProcessState = "terminatedUnreaped" | "potentiallyRunning";

export function repositoryKey(repository: RepositoryRef): string {
  return `${repository.rootId}\0${repository.relativePath}`;
}

export function sameInventoryRepository(
  left: RepositoryRef | null | undefined,
  right: RepositoryRef | null | undefined,
): boolean {
  return (
    left !== null &&
    left !== undefined &&
    right !== null &&
    right !== undefined &&
    left.rootId === right.rootId &&
    left.relativePath === right.relativePath
  );
}

export function isRootRepository(repository: RepositoryRef): boolean {
  return repository.relativePath === "";
}

export function rootRepositoryStatus(
  repository: RepositoryRef,
  statuses: readonly RootRepositoryStatus[],
): RootRepositoryStatus | null {
  if (!isRootRepository(repository)) return null;
  return statuses.find((status) => status.rootId === repository.rootId) ?? null;
}
