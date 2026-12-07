import type { ResourceRef } from "./workbench";

export interface WorkspaceNotifyNotice {
  projectId: string;
  projectGeneration: number;
  transitionEpoch: number;
  rootId: string;
  relativePath: string;
  kind: string;
  /** False for listing/search delivery; Git may be decided separately. */
  gitRelevant?: boolean;
}

export interface WorkspaceNotifyHooks {
  watch(input: {
    stamp: {
      projectId: string;
      projectGeneration: number;
      transitionEpoch: number;
    };
    roots: Array<{ rootId: string }>;
  }): Promise<{ generation: number }>;
  unwatch(input: { projectId: string }): Promise<void>;
  listen(emit: (value: unknown) => void): Promise<() => void>;
  invalidate(
    notice: WorkspaceNotifyNotice,
    listing: ResourceRef,
  ): void | Promise<void>;
  dispose?(): void;
}

export interface LiveProjectNotifyStamp {
  projectId: string;
  projectGeneration: number;
  transitionEpoch: number;
  roots: Array<{ rootId: string }>;
}

export function isIgnoreRuleFile(relativePath: string): boolean {
  return /(?:^|\/)\.(?:git)?ignore$/i.test(relativePath);
}
