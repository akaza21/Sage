import { lazy, Suspense, useMemo } from "react";
import { useChatArtifacts } from "../../../shared/state/chatArtifactsStore";

const LazyArtifactCards = lazy(() =>
  import("./ArtifactCard").then((module) => ({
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
