import { useEffect, useId, useRef, useState } from "react";

import type {
  AcpItem,
  UserInputAnswer,
  UserInputQuestion,
  UserInputRequest,
} from "../../../domain/acp";
import { USER_INPUT_MAX_QUESTIONS } from "../../../domain/acpPermission";
import { acpDesktop } from "../../../services/acpDesktop";
import { ChevronDown, ChevronUp, X } from "../../../ui/leanIcons";
import { approvalHold, resolveApproval } from "../useApprovalSlot";
import {
  arrivalFocusAllowed,
  logCardArrival,
  parkFocus,
  useCardKeyGuard,
} from "./approvalCard";
import { ToolKindIcon } from "./ToolKindIcon";
import {
  type FieldState,
  UserInputField,
  initialField,
  isAnswered,
  isSendable,
} from "./UserInputField";
import "./user-input-prompt.css";

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

function useSecondsLeft(deadline: number | null) {
  const left = () =>
    deadline === null
      ? null
      : Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
  const [seconds, setSeconds] = useState(left);
  useEffect(() => {
    if (deadline === null) return;
    const timer = window.setInterval(() => {
      const next = left();
      setSeconds(next);
      if (!next) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [deadline]); // eslint-disable-line react-hooks/exhaustive-deps
  return seconds;
}

function countdown(seconds: number) {
  const minutes = Math.floor(seconds / 60);
  const rest = String(seconds % 60).padStart(2, "0");
  return minutes >= 60
    ? `${Math.floor(minutes / 60)}h ${minutes % 60}m`
    : `${minutes}:${rest}`;
}

function answerOf(
  question: UserInputQuestion,
  field: FieldState,
  text: string | undefined,
): UserInputAnswer {
  const labels = field.picked.map((at) => question.options![at]!.label);
  const typed = field.other && field.text === "ok" ? { text } : {};
  if (question.multiSelect) {
    return {
      questionId: question.id,
      ...(labels.length > 0 ? { selectedOptions: labels } : {}),
      ...typed,
    };
  }
  return labels.length > 0
    ? { questionId: question.id, selectedOption: labels[0] }
    : { questionId: question.id, ...typed };
}

export function UserInputPrompt({
  item,
  userInput,
  items,
  focused = true,
  canTakeFocus = () => true,
}: {
  item: PermissionProjectionItem;
  userInput: UserInputRequest;
  items: readonly PermissionProjectionItem[];
  focused?: boolean;
  canTakeFocus?: () => boolean;
  onCancelTurn?: () => void;
}) {
  const questions = userInput.questions.slice(0, USER_INPUT_MAX_QUESTIONS);
  const confirm = questions.length === 1 && questions[0]?.kind === "confirm";
  const link = userInput.url;
  const formId = useId();
  const sectionRef = useRef<HTMLElement>(null);
  const keyGuard = useCardKeyGuard({ ownRepeats: !confirm });
  // Text stays in the uncontrolled fields so a secret never enters React state
  // or the DOM text.
  const textRefs = useRef<(HTMLInputElement | HTMLTextAreaElement | null)[]>(
    [],
  );
  const [fields, setFields] = useState(() => questions.map(initialField));
  const [announce, setAnnounce] = useState(false);
  // Collapsed keeps the fields mounted (typed text survives) and shows the
  // header only.
  const [collapsed, setCollapsed] = useState(false);
  // null: nothing sent; true: in flight; false: failed to send.
  const [sent, setSent] = useState<boolean | null>(null);
  const [deadline] = useState(() =>
    userInput.autoResolutionMs === undefined
      ? null
      : (Number.isFinite(item.createdAt) && item.createdAt > 0
          ? item.createdAt
          : Date.now()) + userInput.autoResolutionMs,
  );
  const secondsLeft = useSecondsLeft(deadline);
  useEffect(() => {
    // A Deny pressed on the loading fallback carries into the card.
    approvalHold.denies.get(item.id)?.catch(() => setSent(false));
    const card = sectionRef.current;
    logCardArrival(item, card);
    // Each request mounts its own card (keyed), so a field of this card can
    // only hold focus from this card's own arrival (a replayed effect).
    const active = document.activeElement;
    if (active !== card && card?.contains(active)) return;
    if (arrivalFocusAllowed(item.id, card, focused, canTakeFocus)) {
      card
        ?.querySelector<HTMLElement>(
          "input:not(:disabled), textarea:not(:disabled), button[type=submit]",
        )
        ?.focus();
    } else {
      parkFocus(card);
      setAnnounce(true);
    }
    // Focus is decided once per request; later renders never steal it.
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const pending = sent ?? approvalHold.denies.has(item.id);
  const complete =
    confirm ||
    questions.every(
      (question, index) =>
        isSendable(question, fields[index]!) &&
        (question.optional || isAnswered(question, fields[index]!)),
    );
  const decide = (send: () => Promise<unknown>) => {
    if (pending) return;
    approvalHold.at = Date.now();
    setSent(true);
    void send().catch(() => setSent(false));
  };
  const decline = () => decide(() => resolveApproval(item, "deny"));
  const submit = () => {
    if (!complete) return;
    if (confirm) {
      decide(() => resolveApproval(item, "allowOnce"));
      return;
    }
    const answers = questions.flatMap((question, index) =>
      isAnswered(question, fields[index]!)
        ? [answerOf(question, fields[index]!, textRefs.current[index]?.value)]
        : [],
    );
    decide(() =>
      acpDesktop.answerUserInput({
        projectId: item.projectId,
        chatId: item.chatId,
        sessionId: item.sessionId,
        turnId: item.turnId,
        runtimeEpoch: item.runtimeEpoch,
        requestId: item.payload.requestId,
        answers,
      }),
    );
  };
  const title = link
    ? "The agent asks you to open a link"
    : questions.length > 1
      ? "The agent has questions"
      : "The agent has a question";
  return (
    <section
      ref={sectionRef}
      tabIndex={-1}
      className="acp-permission-prompt acp-user-input"
      data-collapsed={collapsed || undefined}
      role="group"
      aria-label={link ? "Agent link" : "Agent question"}
      data-acp-item-id={item.id}
      {...keyGuard}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          decline();
          return;
        }
        // With one question, 1 to 4 pick its options, as on the approval card.
        const digit = Number(event.key);
        const target = event.target as HTMLElement;
        if (
          collapsed ||
          questions.length !== 1 ||
          !(digit >= 1 && digit <= 4) ||
          target.matches("textarea, input:not([type=radio], [type=checkbox])")
        )
          return;
        const option = sectionRef.current?.querySelectorAll<HTMLInputElement>(
          ".acp-user-input__option input",
        )[digit - 1];
        if (!option || option.disabled) return;
        event.preventDefault();
        option.focus();
        option.click();
      }}
    >
      <header className="acp-permission-prompt__kind">
        <ToolKindIcon kind="other" />
        <p className="acp-permission-prompt__question">{title}</p>
        {items.length > 1 ? <span>1 of {items.length}</span> : null}
        <div className="acp-user-input__head-actions">
          <button
            type="button"
            className="pill-button pill-button--inline"
            aria-expanded={!collapsed}
            aria-label={collapsed ? "Expand question" : "Collapse question"}
            data-tooltip={collapsed ? "Expand" : "Collapse"}
            onClick={() => setCollapsed((value) => !value)}
          >
            {collapsed ? (
              <ChevronUp size={14} aria-hidden="true" />
            ) : (
              <ChevronDown size={14} aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            className="pill-button pill-button--inline"
            aria-label={link ? "Cancel link" : "Cancel question"}
            data-tooltip="Cancel"
            disabled={pending}
            onClick={decline}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>
      {item.payload.reason ? (
        <p className="acp-user-input__message">{item.payload.reason}</p>
      ) : null}
      {link ? (
        <p className="acp-user-input__link">
          Opens <b>{link.host}</b> in your browser:
          <code>{link.url}</code>
        </p>
      ) : null}
      <form
        id={formId}
        className="acp-user-input__questions"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        {questions.map((question, index) => (
          <UserInputField
            key={question.id}
            question={question}
            index={index}
            name={`${formId}-${index}`}
            field={fields[index]!}
            pending={pending}
            textRef={(input) => {
              textRefs.current[index] = input;
            }}
            onChange={(next) =>
              setFields((current) =>
                current.map((old, at) => (at === index ? next : old)),
              )
            }
          />
        ))}
      </form>
      {secondsLeft !== null ? (
        <p className="acp-user-input__timer">
          {secondsLeft > 0
            ? `Closes unanswered in ${countdown(secondsLeft)}`
            : "Closing unanswered…"}
        </p>
      ) : null}
      {sent === false ? (
        <p className="acp-permission__error" role="alert">
          This answer could not be sent. Try again, or cancel the turn.
        </p>
      ) : null}
      <p className="sr-only" role="status">
        {announce ? `Question from the agent: ${title}` : null}
      </p>
      <div className="acp-permission-prompt__actions">
        <button
          className="button--compact"
          type="button"
          disabled={pending}
          onClick={decline}
        >
          Skip
        </button>
        <button
          className="button--compact acp-permission-prompt__submit"
          type="submit"
          form={formId}
          disabled={pending || !complete}
        >
          {link ? "Open link" : confirm ? "Allow once" : "Submit"}
        </button>
      </div>
    </section>
  );
}
