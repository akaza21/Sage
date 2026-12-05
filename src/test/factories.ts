import type {
  HarnessDefinition,
  ProjectSummary,
  WorkbenchTab,
} from "../domain/workbench";

export interface Deferred<T = void> {
  promise: Promise<T>;
  resolve: (value: T | PromiseLike<T>) => void;
  reject: (reason?: unknown) => void;
}

export function deferred<T = void>(): Deferred<T> {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

export function makeTab(
  overrides: Partial<WorkbenchTab> & { id?: string } = {},
): WorkbenchTab {
  return {
    id: "chat:1",
    kind: "chat",
    title: "Chat",
    position: 0,
    pinned: false,
    dirty: false,
    ...overrides,
  };
}

export function makeHarness(
  overrides: Partial<HarnessDefinition> = {},
): HarnessDefinition {
  return {
    id: "claude-code",
    name: "Claude Code",
    description: "ACP harness",
    source: "builtIn",
    transport: "acp",
    installState: "available",
    bindingId: "claude-code-sdk",
    accountModelDiscovery: false,
    ...overrides,
  } as HarnessDefinition;
}

export function makeProject(
  overrides: Partial<ProjectSummary> = {},
): ProjectSummary {
  return {
    id: "project-a",
    name: "Project A",
    roots: [
      {
        id: "root-a",
        name: "repo",
        ordinal: 0,
        availability: "available",
        message: null,
      },
    ],
    ...overrides,
  };
}
