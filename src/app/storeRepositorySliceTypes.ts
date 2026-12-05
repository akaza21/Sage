import type {
  GitFileMutationAction,
  GitProcessState,
  RepositoryRef,
  RepositorySummary,
  ResourceRef,
  RootRepositoryStatus,
} from "../domain/workbench";

export interface RepositoryCheckout {
  rootId: string;
  branch: string;
}

export interface RepositoryCheckoutError extends RepositoryCheckout {
  kind: "failed" | "effectUnknown" | "containment";
  message: string;
  processState?: GitProcessState;
}

export interface RepositoryCheckoutSlice {
  repositoryCheckout: RepositoryCheckout | null;
  repositoryCheckoutError: RepositoryCheckoutError | null;
  checkoutLocalBranch: (rootId: string, branch: string) => Promise<boolean>;
  createLocalBranch: (rootId: string, branch: string) => Promise<boolean>;
  deleteLocalBranch: (rootId: string, branch: string) => Promise<boolean>;
  renameLocalBranch: (
    rootId: string,
    from: string,
    to: string,
  ) => Promise<boolean>;
}

export interface RepositoryCommit {
  rootId: string;
}

export interface RepositoryCommitError extends RepositoryCommit {
  kind: "failed" | "effectUnknown" | "containment";
  message: string;
  processState?: GitProcessState;
}

export interface RepositoryCommitSlice {
  repositoryCommit: RepositoryCommit | null;
  repositoryCommitError: RepositoryCommitError | null;
  abortInProgress: (rootId: string) => Promise<boolean>;
  commitRepository: (rootId: string, message: string) => Promise<boolean>;
  continueCherryPick: (rootId: string) => Promise<boolean>;
  continueRebase: (rootId: string) => Promise<boolean>;
  continueRevert: (rootId: string) => Promise<boolean>;
  clearRepositoryCommitError: (rootId: string) => void;
}

export type RepositoryInventoryPhase = "idle" | "loading" | "ready" | "error";
export type RepositoryStatusPhase = "idle" | "loading" | "ready" | "error";

export interface RepositoryInventorySlice {
  repositoryInventoryPhase: RepositoryInventoryPhase;
  repositoryInventoryError: string | null;
  repositoryRefs: RepositoryRef[];
  /** Folder-of-repositories rows; empty when the root is itself a repository. */
  repositorySummaries: RepositorySummary[];
  repositoryDiscoveryTruncated: boolean;
  repositoryInventoryProjectScope: string | null;
  repositoryInventoryRequestGeneration: number;
  selectedRepository: RepositoryRef | null;
  selectedRepositoryStatus: RootRepositoryStatus | null;
  repositoryStatusPhase: RepositoryStatusPhase;
  repositoryStatusError: string | null;
  repositoryStatusRequestGeneration: number;
  /** `background` keeps the shown list and changes until fresh ones arrive. */
  loadRepositoryInventory: (options?: {
    background?: boolean;
  }) => Promise<void>;
  selectRepository: (
    repository: RepositoryRef,
    options?: { background?: boolean },
  ) => Promise<void>;
}

export interface RepositoryMutation {
  resource: ResourceRef;
  action: GitFileMutationAction;
}

export interface RepositoryMutationError extends RepositoryMutation {
  kind: "failed" | "effectUnknown" | "containment";
  message: string;
  processState?: GitProcessState;
}

export interface RepositoryMutationSlice {
  repositoryMutation: RepositoryMutation | null;
  repositoryMutationError: RepositoryMutationError | null;
  clearRepositoryMutationError: () => void;
  mutateRepositoryFile: (
    resource: ResourceRef,
    action: GitFileMutationAction,
    discardConfirmed?: boolean,
  ) => Promise<boolean>;
  mutateRepositoryPaths: (
    resources: ResourceRef[],
    action: "stage" | "unstage" | "discard",
    discardConfirmed?: boolean,
  ) => Promise<boolean>;
}

export type RepositoryRemoteAction = "fetch" | "push" | "pull";

export interface RepositoryRemote {
  rootId: string;
  remote: string | null;
  action: RepositoryRemoteAction;
}

export interface RepositoryRemoteError extends RepositoryRemote {
  kind: "failed" | "effectUnknown" | "containment";
  message: string;
  processState?: GitProcessState;
}

export interface RepositoryRemoteSlice {
  repositoryRemote: RepositoryRemote | null;
  repositoryRemoteError: RepositoryRemoteError | null;
  fetchRemote: (rootId: string, remote: string) => Promise<boolean>;
  pullRepository: (rootId: string) => Promise<boolean>;
  pushRemote: (rootId: string, remote: string) => Promise<boolean>;
}
