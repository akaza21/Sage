import { createContext } from "react";
import type { AcpChatPage } from "../../../domain/acp";
import type { AgentArtifactOpenHandler } from "../../../domain/agentArtifact";
import type { ProjectRootSummary } from "../../../domain/workbench";

export type AcpChatPresentationProps = {
  page: AcpChatPage;
  onOpenResource?: AgentArtifactOpenHandler;
  onOpenInEditor?: AgentArtifactOpenHandler;
  hasEarlier: boolean;
  loadingEarlier: boolean;
  historyError: string | null;
  onLoadEarlier?: () => void;
  projectRoots: readonly Pick<ProjectRootSummary, "id" | "name" | "ordinal">[];
  retentionIncomplete: boolean;
  onRetry?: () => void;
  onReviewChanges?: () => void;
  /** Omit for inline files; null reserves a dock that is sleeping or mounting. */
  editSummaryContainer?: HTMLElement | null;
};

export const AcpProjectionOwnerContext =
  createContext<ReadonlySet<string> | null>(null);

/** The page whose prompts the transcript renders, for their lazy actions. */
export const PromptPageContext = createContext<AcpChatPage | null>(null);
