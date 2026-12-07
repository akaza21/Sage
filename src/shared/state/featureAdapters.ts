import type { ComponentType, RefObject } from "react";
import type { ProjectionRevision } from "../../domain/acp";
import type {
  AcpChatPage,
  TurnProjection,
} from "../../domain/acp/acpProjection";
import type { AgentDiffRef } from "../../domain/agentDiff";
import type { EditorLanguage } from "../../domain/editorLanguage";
import type { TranscriptQuote } from "../../domain/transcriptQuote";
import type {
  EditorDocument as Doc,
  FileDiff,
  ProjectSummary,
  RenameProjectFileResult as RenameFileRes,
  RenameProjectFolderResult as RenameDirRes,
  ResourceRef as Ref,
} from "../../domain/workbench";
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
  operation: "created" | "updated" | "deleted" | "renamed" | "unknown";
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

export interface FieldDictationMicSlotProps {
  text: string;
  onTextChange: (v: string) => void;
  scope: string;
  suspended?: boolean;
  inputRef: RefObject<HTMLInputElement | HTMLTextAreaElement | null>;
  maxBytes?: number;
  singleLine?: boolean;
  copyOnDismiss?: boolean;
}

type RenameExpect = {
  projectId: string;
  projectGeneration: number;
  transitionEpoch: number;
  source: Ref;
  target: Ref;
};

type SummaryOut = { changes: readonly ChatEditSummaryChangeLike[] };
type Span = { from: number; to: number; className: string };

export interface FeatureAdapters {
  editorCtrl: () => {
    ready: (d: Doc) => unknown;
    discard: (
      b: unknown,
      ok: (r: Ref) => boolean,
      force?: boolean,
    ) => Promise<Doc | null>;
  };
  notify: Load<WorkspaceNotifyTuple>;
  diff: Load<{ snapshotFileDiff: (r: Ref, o: string, n: string) => FileDiff }>;
  chatEdit: Load<{
    projectTurnEditSummary: (p: AcpChatPage, t: TurnProjection) => SummaryOut;
    projectChatEditSummary: (p: AcpChatPage) => SummaryOut;
  }>;
  admission: Load<AgentDiffAdmissionAdapter>;
  rename: Load<{
    validateFileRenameResult: (r: RenameFileRes, e: RenameExpect) => boolean;
    validateFolderRenameResult: (r: RenameDirRes, e: RenameExpect) => boolean;
  }>;
  chatRuntime: Def<{ ids: readonly string[]; visible: boolean }>;
  history: Load<Record<string, unknown>>;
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
  signIn: Load<Record<string, unknown>>;
  downloads: Def<{ tabId: string; downloads: readonly never[] }>;
  mermaid: Load<{
    renderMermaidToSvg: (
      s: string,
    ) => Promise<{ svg: SVGSVGElement; width: number }>;
  }>;
  chatSearch: Load<Record<string, unknown>>;
  fieldMic: Def<FieldDictationMicSlotProps>;
}

export const featureLoaders = {} as FeatureAdapters;

export function registerFeatureAdapters(next: Partial<FeatureAdapters>): void {
  Object.assign(featureLoaders, next);
}

/** App stores bound on creation so shared state never imports src/app. */
export const agentPaneStores: {
  workbench?: { getState(): { activeTabId: string | null } };
  subagent?: { getState(): { select(selected: boolean): void } };
} = {};
