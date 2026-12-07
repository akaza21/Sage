import {
  useContext,
  useId,
  useState,
  type ComponentProps,
  type ComponentType,
  type ReactNode,
} from "react";
import { lucideIcon } from "../../../ui/leanIconCore";
import { Ellipsis } from "../../../ui/leanIcons";
import { isSideChatId } from "../../../shared/state/sideChatState";
import { AnswerActionButton } from "../acp/turns/AcpTurnDates";
import { ComposerMenuLoading } from "../commands/ComposerMenuLoading";
import { lazyParts } from "../../../ui/lazyPartsFactory";
import type { AnswerMoreActions } from "./ForkChat";
import type * as ConversationChunk from "./ConversationActions";
import type { AcpChatPage, AcpItem, TurnProjection } from "../../../domain/acp";
import { pageConversationActions } from "./conversationActionAvailability";
import { ConversationRequestContext } from "../home/newProjectChat";
import { PromptPageContext } from "../acp/acpChatPresentationTypes";

const Undo2 = lucideIcon("undo-2", [
  "M9 14 4 9l5-5",
  "M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11",
]);

const ConversationPart = lazyParts<typeof ConversationChunk>(
  () => import("./ConversationActions"),
);

type ConversationViewProps = {
  [K in keyof typeof ConversationChunk]: { view: K } & ComponentProps<
    (typeof ConversationChunk)[K]
  >;
}[keyof typeof ConversationChunk];

export function ConversationView({ view, ...props }: ConversationViewProps) {
  return (
    <ConversationPart
      part={view}
      {...props}
      onLoadFailed={(props as { onClose?: () => void }).onClose}
    />
  );
}

// Every prompt re-renders on each page update; the page is folded once into
// its offered turns, so each prompt is a lookup. Weak keys retain nothing
// after a page is replaced.
const folded = new WeakMap<
  AcpChatPage,
  ReturnType<typeof pageConversationActions>
>();
const offeredTurns = (page: AcpChatPage) => {
  let offered = folded.get(page);
  if (!offered) folded.set(page, (offered = pageConversationActions(page)));
  return offered;
};

/** Time, copy, inline Undo, and optional fork menu beneath the user prompt. */
export function PromptActions({
  item,
  turn,
  row: AnswerActions,
}: {
  item: AcpItem;
  turn: TurnProjection;
  /** The transcript's AnswerActions, handed in so this chunk never imports it. */
  row: ComponentType<{
    text: string;
    createdAt?: number;
    prompt?: boolean;
    children?: ReactNode;
  }>;
}) {
  const page = useContext(PromptPageContext);
  const requestFork = useContext(ConversationRequestContext);
  if (!page || item.kind !== "text" || item.payload.role !== "user")
    return null;
  const actions = offeredTurns(page).get(turn.id);
  const text = item.payload.text;
  return (
    <AnswerActions text={text} createdAt={item.createdAt} prompt>
      {actions?.rewind && requestFork ? (
        <AnswerActionButton
          label="Undo to this point"
          onClick={() =>
            requestFork({
              kind: "rewind",
              chatId: page.chatId,
              turnId: turn.id,
              text,
            })
          }
        >
          <Undo2 size={14} aria-hidden="true" />
        </AnswerActionButton>
      ) : null}
      {actions?.fork ? <MessageActionsTrigger page={page} turn={turn} /> : null}
    </AnswerActions>
  );
}

function canForkAnswer(page: AcpChatPage, forkable?: boolean) {
  const turn =
    forkable && !isSideChatId(page.chatId) ? page.turns.at(-1) : undefined;
  const s =
    turn?.state === "completed" && turn.sessionId === page.currentSessionId
      ? page.sessions.find((x) => x.id === turn.sessionId)
      : undefined;
  const r = s?.residency === "hot" ? s.capabilities?.rewind : undefined;
  return !!(r?.forkAt && (r.targets === "latestTurn" || r.forkLatest));
}

/** Row chrome shares the already visible transcript controls; details load on open. */
export function MessageActionsTrigger(
  props: Omit<
    ComponentProps<typeof AnswerMoreActions>,
    "trigger" | "onDismiss" | "menuId"
  >,
) {
  const menuId = useId();
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
  const close = () => setTrigger(null);
  const ref = { current: trigger };
  const showMore = Boolean(
    props.turn || canForkAnswer(props.page, props.forkable),
  );
  if (!showMore) return null;
  return (
    <>
      <AnswerActionButton
        label={props.turn ? "Message actions" : "More actions"}
        aria-haspopup="menu"
        aria-expanded={!!trigger}
        aria-controls={trigger ? menuId : undefined}
        data-fork-trigger={props.forkable || undefined}
        onClick={(e) => setTrigger(trigger ? null : e.currentTarget)}
      >
        <Ellipsis size={14} aria-hidden="true" />
      </AnswerActionButton>
      {trigger && (
        <ConversationPart
          part="AnswerMoreActions"
          {...props}
          trigger={ref}
          menuId={menuId}
          onDismiss={close}
          onLoadFailed={close}
          fallback={<ComposerMenuLoading triggerRef={ref} onDismiss={close} />}
        />
      )}
    </>
  );
}
