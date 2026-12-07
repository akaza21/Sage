import type { ComponentType } from "react";
import type { TurnProjection } from "../../../domain/acp";
import { createContext } from "react";
import type { AcpChatPage } from "../../../domain/acp";

export function isNewProjectChat({
  useNativeAcp,
  page,
  project,
  projectTransitioning,
  loadingEarlier,
  historyError,
  hasEarlier,
  retentionIncomplete,
}: {
  useNativeAcp: boolean;
  page: AcpChatPage | null;
  project: { id: string } | null;
  projectTransitioning: boolean;
  loadingEarlier: boolean;
  historyError: string | null;
  hasEarlier: boolean;
  retentionIncomplete: boolean;
}) {
  return Boolean(
    useNativeAcp &&
    project &&
    page?.projectId === project.id &&
    page.turns.length === 0 &&
    !page.importedHistory &&
    !page.forkedFrom &&
    !projectTransitioning &&
    !loadingEarlier &&
    !historyError &&
    !hasEarlier &&
    page.nextCursor === null &&
    !retentionIncomplete,
  );
}

interface ForkChatRequest {
  chatId: string;
  turnId: string;
  keyboard: boolean;
}

export interface RewindChatRequest {
  chatId: string;
  turnId: string;
  text: string;
  kind: "rewind";
}

export type ConversationRequest = ForkChatRequest | RewindChatRequest;

export const ConversationRequestContext = createContext<
  ((request: ConversationRequest) => void) | null
>(null);

/** A transcript turn as the chat presentation renders it. */
export type TurnView = ComponentType<{
  page: AcpChatPage;
  turn: TurnProjection;
  inherited?: boolean;
}>;

/** Bound by AcpChatProjection so fork history loads Turn without a cycle. */
export const turnViews: { load?: () => Promise<{ Turn: TurnView }> } = {};
