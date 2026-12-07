import { useWorkbenchStore, type WorkbenchState } from "../../app/store";
import type {
  AcpChatPage,
  ProjectionRevision,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import type { WorkbenchTab } from "../../domain/chat";
import type { HarnessDefinition } from "../../domain/harness";
import type { AgentRailChat } from "../../domain/project";

export {
  TOOL_KIND_PRESENTATIONS,
  errorItem,
  fileChangeItem,
  planItem,
  textItem,
  thoughtItem,
  toolItem,
} from "../../../tests/ui/fixtures/visualItemBuilders";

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

export function tab<T extends Partial<WorkbenchTab> = Partial<WorkbenchTab>>(
  overrides: T = {} as T,
): WorkbenchTab & T {
  return {
    id: "tab-1",
    kind: "file",
    title: "index.ts",
    position: 0,
    pinned: false,
    dirty: false,
    ...overrides,
  };
}

export function chatTab(
  idOrOverrides?: string | Partial<WorkbenchTab>,
  overrides: Partial<WorkbenchTab> = {},
): WorkbenchTab {
  const patch =
    typeof idOrOverrides === "string"
      ? { id: idOrOverrides, ...overrides }
      : (idOrOverrides ?? {});
  return {
    id: "chat-a",
    kind: "chat",
    title: "Chat",
    position: 0,
    pinned: false,
    dirty: false,
    ...patch,
  };
}

export function railChat(
  idOrOverrides?: string | Partial<AgentRailChat>,
  overrides: Partial<AgentRailChat> = {},
): AgentRailChat {
  const patch =
    typeof idOrOverrides === "string"
      ? { id: idOrOverrides, ...overrides }
      : (idOrOverrides ?? {});
  return {
    id: "chat-a",
    title: "Chat",
    pinned: false,
    position: 0,
    ...patch,
  };
}

type HarnessInstallState = HarnessDefinition["installState"];

export type HarnessOverrides = Partial<
  Omit<HarnessDefinition, "transport" | "installState" | "bindingId">
> & {
  transport?: HarnessDefinition["transport"];
  installState?: HarnessInstallState;
  bindingId?: string | null;
};

type AcpAvailableHarness = Extract<
  HarnessDefinition,
  { transport: "acp"; installState: "available" }
>;
type AcpOtherHarness = Extract<
  HarnessDefinition,
  { transport: "acp"; installState: Exclude<HarnessInstallState, "available"> }
>;
type LegacyHarness = Extract<
  HarnessDefinition,
  { transport: "legacySimulator" }
>;

export function harness<T extends HarnessOverrides = Record<string, never>>(
  overrides: T = {} as T,
): T extends { transport: "legacySimulator" }
  ? LegacyHarness
  : T extends { installState: Exclude<HarnessInstallState, "available"> }
    ? AcpOtherHarness
    : AcpAvailableHarness {
  const base = {
    id: "codex",
    name: "Codex",
    description: "ACP",
    source: "builtIn" as const,
    transport: "acp" as const,
    installState: "available" as const,
    bindingId: "codex-app-server" as string | null,
    accountModelDiscovery: false,
  };
  const merged: HarnessOverrides = { ...base, ...overrides };
  if (merged.transport === "legacySimulator" && !("bindingId" in overrides)) {
    merged.bindingId = null;
  }
  return merged as never;
}

export function acpEnvelope(overrides: Partial<AcpChatPage> = {}): AcpChatPage {
  return {
    projectId: "project-a" as SageProjectId,
    chatId: "chat-a" as SageChatId,
    title: "Chat",
    projectionRevision: "1" as ProjectionRevision,
    currentSessionId: null,
    sessions: [],
    turns: [],
    nextCursor: null,
    ...overrides,
  };
}

export function seedChatWorkbench(
  overrides: Partial<WorkbenchState> & {
    chatId?: string;
    chatTitle?: string;
    projectId?: string;
    projectName?: string;
  } = {},
): void {
  const {
    chatId = "chat-a",
    chatTitle = "Chat",
    projectId = "project-a",
    projectName = "A",
    ...rest
  } = overrides;
  useWorkbenchStore.setState({
    project: { id: projectId, name: projectName, roots: [] },
    tabs: [chatTab(chatId, { title: chatTitle })],
    activeTabId: chatId,
    ...rest,
  });
}
