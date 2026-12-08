import {
  useEffect,
  useId,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { useUiAppearanceStore } from "../../../shared/state/uiAppearanceStore";
import { ChevronRight } from "../../../ui/leanIcons";

import type { AcpItem, TurnProjection } from "../../../domain/acp";
import type { ChatMessage } from "../../../domain/chat";
import { TurnDaySeparator } from "../acp/turns/AcpTurnDates";
import {
  terminalTurnStates,
  turnStateLabels,
} from "../acp/turns/statusSemantics";
import { WorkedTurnTerminal } from "../acp/activity/WorkedRows";
import { liveThinking } from "../acp/activity/WorkedRows";
import { AnswerActions } from "./AnswerActions";
import { NoticePart } from "../lazyParts";
import {
  ConversationRequestContext,
  type ConversationRequest,
} from "../home/newProjectChat";
import "./chat-transcript-work.css";
import { formatDuration } from "./transcriptSummary";

const isAssistantText = (
  item: AcpItem,
): item is Extract<AcpItem, { kind: "text" }> =>
  item.kind === "text" &&
  item.payload.role === "assistant" &&
  !!item.payload.text.trim();

export function ChatTranscriptTurnSummary({
  turn,
  hasActivities,
  children,
  steered,
  runningHeading = true,
  aside,
}: {
  turn: TurnProjection;
  hasActivities: boolean;
  children?: ReactNode;
  steered?: readonly ReactNode[];
  runningHeading?: boolean;
  /** Sits beside the settled heading, such as the folded plan chip. */
  aside?: ReactNode;
}) {
  const terminal = terminalTurnStates.has(turn.state);
  const verbose = useUiAppearanceStore(
    (s) => s.appearance.conversationSteps === "verbose",
  );
  const [manualExpanded, setManualExpanded] = useState<boolean | null>(null);
  const expanded = manualExpanded ?? verbose;
  const [nowMs, setNowMs] = useState(() => Date.now());
  const groupsId = useId();
  useEffect(() => {
    if (terminal) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [terminal, turn.id]);
  const verb = terminal ? "Worked" : "Working";
  const duration =
    turn.state === "waitingApproval" || turn.state === "waitingUser"
      ? turnStateLabels[turn.state]
      : (formatDuration(
          verb,
          turn.createdAt,
          terminal ? turn.terminalAt : nowMs,
        ) ?? verb);

  if (terminal && !hasActivities) {
    if (!turn.items.some(isAssistantText)) return null;
    return (
      <div className="chat-transcript-work">
        <div className="chat-transcript-work__heading">{duration}</div>
        {aside}
      </div>
    );
  }
  const open = !terminal || expanded;
  const groups =
    (open && children) || steered?.length ? (
      <WorkedTurnTerminal value={terminal}>
        <div
          id={groupsId}
          className={`chat-transcript-work__groups${terminal && expanded ? " stagger-reveal" : ""}`}
        >
          {open ? children : steered}
        </div>
      </WorkedTurnTerminal>
    ) : null;

  if (!terminal) {
    const thinking = hasActivities ? null : liveThinking;
    if (!runningHeading && thinking) return thinking;
    return (
      <div className="chat-transcript-work chat-transcript-work--running">
        <div className="chat-transcript-work__heading">{duration}</div>
        {thinking ?? groups}
      </div>
    );
  }

  return (
    <>
      <div className="chat-transcript-work">
        <button
          type="button"
          className="chat-transcript-work__heading chat-transcript-work__toggle"
          aria-expanded={expanded}
          aria-controls={expanded ? groupsId : undefined}
          onClick={() => setManualExpanded(!expanded)}
        >
          {duration}
          <ChevronRight
            size={12}
            className="chat-transcript-work__chevron"
            aria-hidden="true"
          />
        </button>
        {aside}
      </div>
      {groups}
    </>
  );
}

export function ChatTranscriptFooter({
  messages,
}: {
  messages: readonly ChatMessage[];
}) {
  const assistant = [...messages]
    .reverse()
    .find((message) => message.role === "assistant");
  if (!assistant?.text.trim()) return null;
  return (
    <>
      <TurnDaySeparator
        timestamp={
          Number.isFinite(assistant.createdAt) ? assistant.createdAt : null
        }
      />
      <AnswerActions text={assistant.text} />
    </>
  );
}

// A separate host: the source answer may disappear during a project switch.
export function ForkChatDialogHost({
  children,
  focusRoot,
}: {
  children: ReactNode;
  focusRoot: RefObject<HTMLDivElement | null>;
}) {
  const [request, setRequest] = useState<ConversationRequest | null>(null);
  return (
    <ConversationRequestContext.Provider value={setRequest}>
      {children}
      {request && (
        <NoticePart
          part="ConversationView"
          view="ConversationDialog"
          request={request}
          focusRoot={focusRoot}
          onClose={() => setRequest(null)}
          onLoadFailed={() => setRequest(null)}
        />
      )}
    </ConversationRequestContext.Provider>
  );
}
