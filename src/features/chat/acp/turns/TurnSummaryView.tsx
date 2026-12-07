import type { ReactNode } from "react";
import type { AcpItem, TurnProjection } from "../../../../domain/acp";
import type { AgentArtifactOwner } from "../../../../domain/agentArtifact";
import { isSideChatId } from "../../../../shared/state/sideChatState";
import { ChatTranscriptTurnSummary } from "../../transcript/ChatTranscriptFooter";
import type { AcpChatPresentationProps } from "../acpChatPresentationTypes";
import { DeferredBrowserOperations as BrowserOperations } from "../activity/DeferredChatDetails";
import { PrimaryActivities } from "../activity/PrimaryActivities";
import { PlanChip } from "../activity/WorkedRows";
import { TurnSessionActivities } from "./TurnSessionActivities";

export interface TurnSummaryViewProps {
  chatId: string;
  turn: TurnProjection;
  items: readonly AcpItem[];
  workingItems: readonly AcpItem[];
  plan?: Extract<AcpItem, { kind: "plan" }>;
  running: boolean;
  interactive: boolean;
  hasActivities: boolean;
  withMeta: boolean;
  itemsOnly: boolean;
  fileReferenceOwner?: AgentArtifactOwner;
  openForTurn?: AcpChatPresentationProps["onOpenResource"];
  renderSteeredItem: (item: AcpItem) => ReactNode;
}

export function TurnSummaryView({
  chatId,
  turn,
  items,
  workingItems,
  plan,
  running,
  interactive,
  hasActivities,
  withMeta,
  itemsOnly,
  fileReferenceOwner,
  openForTurn,
  renderSteeredItem,
}: TurnSummaryViewProps) {
  const content = (
    <>
      {items.length > 0 && (
        <PrimaryActivities
          items={items}
          running={running}
          interactive={interactive}
          fileReferenceOwner={fileReferenceOwner}
          onOpenResource={openForTurn}
        />
      )}
      {withMeta && (
        <>
          <TurnSessionActivities activities={turn.sessionActivities} />
          <BrowserOperations
            operations={turn.browserOperations ?? []}
            collapsed={turn.browserOperationsCollapsed ?? 0}
          />
        </>
      )}
    </>
  );

  if (itemsOnly) return content;

  return (
    <ChatTranscriptTurnSummary
      turn={turn}
      runningHeading={!isSideChatId(chatId)}
      steered={workingItems
        .filter((i) => i.kind === "userPrompt")
        .map(renderSteeredItem)}
      hasActivities={hasActivities}
      aside={plan && <PlanChip item={plan} />}
    >
      {content}
    </ChatTranscriptTurnSummary>
  );
}
