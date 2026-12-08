import type { ComponentType, ReactNode } from "react";
import { FeatureAdapterNotRegisteredError } from "../../domain/errors";
import {
  registerFieldMicLoader,
  type FieldDictationMicSlotProps,
} from "../../ui/LazyFieldMic";
export { FeatureAdapterNotRegisteredError };
import type { AcpItem, ProjectionRevision } from "../../domain/acp";
import type {
  AcpChatPage,
  FileOperation,
  TurnProjection,
} from "../../domain/acp/acpProjection";
import type { AgentDiffRef } from "../../domain/agentDiff";
import type { EditorLanguage } from "../../domain/editorLanguage";
import type { HarnessDefinition } from "../../domain/harness";
import type { TranscriptQuote } from "../../domain/transcriptQuote";
import type { FileDiff } from "../../domain/editor";
import type { ProjectSummary } from "../../domain/project";
import type { ProjectRepositoryStatus } from "../../domain/repository";
import type { ResourceRef as Ref } from "../../domain/resource";
import type {
  LiveProjectNotifyStamp as NotifyStamp,
  WorkspaceNotifyHooks as NotifyHooks,
} from "../../domain/workspaceNotify";

type Load<T> = () => Promise<T>;
type Def<P> = Load<{ default: ComponentType<P> }>;

export type WorkspaceNotifyTuple = readonly [
  string,
  (v: unknown) => unknown[],
  (l: NotifyStamp | null, h: NotifyHooks) => Promise<void>,
];

export interface ChatEditSummaryChangeLike {
  resource:
    | { kind: "resource"; resource: Ref }
    | { kind: "unavailable"; reason: string; displayResource?: Ref | null };
  operation: FileOperation;
  additions: number | null;
  deletions: number | null;
  diffRef?: AgentDiffRef;
  turn?: TurnProjection;
}

export interface AgentDiffAdmissionState {
  project: ProjectSummary | null;
  projectGeneration: number;
  projectTransitioning: boolean;
}

export interface AgentDiffAdmissionAdapter {
  snapshotProjectionRevision: (
    s: AgentDiffAdmissionState,
    r: AgentDiffRef,
  ) => ProjectionRevision | null;
  selectedSnapshotIsCurrent: (
    s: AgentDiffAdmissionState,
    v: AgentDiffRef,
  ) => boolean;
}

type ImportedHistoryAdapter = {
  ImportSessionDialog: () => ReactNode;
  ImportedHistory: ComponentType<{ chatId: string }>;
};

interface HarnessAuthRecoverySlot {
  harnessId: string;
  scope: string;
  receivedAt?: number | null;
  onSignedIn: () => void;
}

type HarnessSignInAdapter = {
  default: ComponentType<{
    turn: TurnProjection;
    page?: AcpChatPage;
    error?: Extract<AcpItem, { kind: "error" }>["payload"];
  }>;
  SignInRequiredMessage: ComponentType<{
    harness: Pick<HarnessDefinition, "name" | "signIn">;
  }>;
  ComposerHarnessMenuExtras: ComponentType<{ disabled?: boolean }>;
  AgentHarnessPanel: () => ReactNode;
  HarnessSignInRecovery: ComponentType<{
    recovery: HarnessAuthRecoverySlot;
    refusal?: ReactNode;
  }>;
  HarnessAccountMenu: ComponentType<{
    avatar: ReactNode;
    onShowHarnesses?: () => void;
  }>;
};

type SummaryOut = { changes: readonly ChatEditSummaryChangeLike[] };
type Span = { from: number; to: number; className: string };

export interface FeatureAdapters {
  notify: Load<WorkspaceNotifyTuple>;
  diff: Load<{
    MAX_SNAPSHOT_DISPLAY_LINES: number;
    snapshotFileDiff: (r: Ref, o: string, n: string) => FileDiff;
  }>;
  chatEdit: Load<{
    projectTurnEditSummary: (p: AcpChatPage, t: TurnProjection) => SummaryOut;
    projectChatEditSummary: (p: AcpChatPage) => SummaryOut;
  }>;
  admission: Load<AgentDiffAdmissionAdapter>;
  chatRuntime: Def<{ ids: readonly string[]; visible: boolean }>;
  history: Load<ImportedHistoryAdapter>;
  transcript: Load<{
    readTranscriptQuote: (
      s: Selection | null,
      c: HTMLElement,
    ) => { quote: TranscriptQuote } | null;
    openSideChat: (id: string, q: TranscriptQuote) => Promise<void>;
  }>;
  codeMirror: Load<{
    highlightCodeSource: (
      s: string,
      l: EditorLanguage,
      ok?: () => boolean,
      max?: number,
    ) => Promise<Span[] | null>;
  }>;
  textReplace: Load<{
    replaceEditorText: (
      k: string,
      e: string,
      n: string,
    ) => "applied" | "changed" | "missing";
  }>;
  signIn: Load<HarnessSignInAdapter>;
  mermaid: Load<{
    renderMermaidToSvg: (
      s: string,
    ) => Promise<{ svg: SVGSVGElement; width: number }>;
  }>;
  fieldMic: Def<FieldDictationMicSlotProps>;
}

type FeatureAdapterKey = keyof FeatureAdapters;

const FEATURE_ADAPTER_KEYS = [
  "notify",
  "diff",
  "chatEdit",
  "admission",
  "chatRuntime",
  "history",
  "transcript",
  "codeMirror",
  "textReplace",
  "signIn",
  "mermaid",
  "fieldMic",
] as const satisfies readonly FeatureAdapterKey[];

type MissingFeatureAdapterKey = Exclude<
  FeatureAdapterKey,
  (typeof FEATURE_ADAPTER_KEYS)[number]
>;
const assertAllFeatureAdapterKeysListed: MissingFeatureAdapterKey extends never
  ? true
  : never = true;
void assertAllFeatureAdapterKeysListed;

const registry: Partial<FeatureAdapters> = {};

function getFeatureAdapter<K extends FeatureAdapterKey>(
  key: K,
): FeatureAdapters[K] {
  const adapter = registry[key];
  if (!adapter) {
    throw new FeatureAdapterNotRegisteredError(key);
  }
  return adapter;
}

export function assertFeatureAdaptersRegistered(): void {
  for (const key of FEATURE_ADAPTER_KEYS) {
    getFeatureAdapter(key);
  }
}

export const featureLoaders: FeatureAdapters = {
  notify: () => getFeatureAdapter("notify")(),
  diff: () => getFeatureAdapter("diff")(),
  chatEdit: () => getFeatureAdapter("chatEdit")(),
  admission: () => getFeatureAdapter("admission")(),
  chatRuntime: () => getFeatureAdapter("chatRuntime")(),
  history: () => getFeatureAdapter("history")(),
  transcript: () => getFeatureAdapter("transcript")(),
  codeMirror: () => getFeatureAdapter("codeMirror")(),
  textReplace: () => getFeatureAdapter("textReplace")(),
  signIn: () => getFeatureAdapter("signIn")(),
  mermaid: () => getFeatureAdapter("mermaid")(),
  fieldMic: () => getFeatureAdapter("fieldMic")(),
};

export function registerFeatureAdapters(next: Partial<FeatureAdapters>): void {
  Object.assign(registry, next);
}

registerFieldMicLoader(() => featureLoaders.fieldMic());

/** App stores bound on creation so shared state never imports src/app. */
export const agentPaneStores: {
  workbench?: { getState(): { activeTabId: string | null } };
  subagent?: { getState(): { select(selected: boolean): void } };
  acp?: {
    hasActiveTurn: (chatId: string | null | undefined) => boolean;
    isPinned: (chatId: string | null | undefined) => boolean;
    activeScopeChatId: () => string | null;
    getSnapshot: (chatId: string) => {
      scope: {
        projectId: string;
        chatId: string;
        projectGeneration: string;
      } | null;
      page: AcpChatPage | null;
    };
  };
} = {};

/** Perf diagnostics hooks bound by src/app/perfDiagnosticsStore. */
export const perfDiagnosticsHooks: {
  recordGitStatusElapsed?: (status: ProjectRepositoryStatus) => void;
} = {};
