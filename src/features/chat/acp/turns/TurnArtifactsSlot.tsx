import type { AcpItem, TurnProjection } from "../../../../domain/acp";
import { NoticePart } from "../../lazyParts";
import { AnswerActions } from "../../transcript/AnswerActions";
import { turnCommand } from "../../../../domain/acp/acpCommand";
import { ItemView } from "../activity/TurnActivityItem";
import { lazy, Suspense, useMemo } from "react";
import { useChatArtifacts } from "../../../../shared/state/chatArtifactsStore";

const LazyArtifactCards = lazy(() =>
  import("../activity/ArtifactCard").then((module) => ({
    default: module.ArtifactCards,
  })),
);

export function TurnArtifactsSlot({
  chatId,
  turnId,
  latest,
  interactive,
}: {
  chatId: string;
  turnId: string;
  latest: boolean;
  interactive: boolean;
}) {
  const chatArtifacts = useChatArtifacts(chatId);
  const turnArtifacts = useMemo(
    () =>
      chatArtifacts.filter(
        (item) => item.turnId === turnId || (item.turnId === null && latest),
      ),
    [chatArtifacts, latest, turnId],
  );
  if (turnArtifacts.length === 0) return null;
  return (
    <Suspense fallback={null}>
      <LazyArtifactCards
        chatId={chatId}
        artifacts={turnArtifacts}
        interactive={interactive}
      />
    </Suspense>
  );
}

// Only the current chat provides this; inherited prompts have no actions.
// Controls follow page-wide eligibility even when their Turn is memoized.

export function renderTurnPrompts(
  items: readonly AcpItem[],
  turn: TurnProjection,
  interactive: boolean,
) {
  // Rows stay unclassed: the lazy actions style them once they mount.
  return items.map((item) => (
    <div key={item.id}>
      <ItemView
        item={item}
        interactive={interactive}
        command={turnCommand(turn)}
      />
      {/* Eligibility is decided in the lazy chunk: zero startup bytes. */}
      <NoticePart
        part="PromptActions"
        turn={turn}
        item={item}
        row={AnswerActions}
      />
    </div>
  ));
}
