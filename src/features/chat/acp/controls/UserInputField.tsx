import { useRef, useState, type ElementType, type ReactNode } from "react";
import type { UserInputQuestion } from "../../../../domain/acp";
import { USER_INPUT_TEXT_BYTES } from "../../../../domain/acp/acpPermission";
import { utf8ByteLength } from "../../../../domain/text";
import { LazyFieldMic } from "../../../../ui/LazyFieldMic";

/** Renders backtick-delimited spans as inline code pills without markdown overhead. */
export function renderInlineCode(text: string): ReactNode {
  if (!text.includes("`")) return text;
  const parts = text.split(/(`[^`\n]+`)/g);
  return parts.map((part, at) =>
    part.length > 2 && part.startsWith("`") && part.endsWith("`") ? (
      <code key={at} className="acp-user-input__code">
        {part.slice(1, -1)}
      </code>
    ) : (
      part
    ),
  );
}

export type TextState =
  "empty" | "ok" | "tooLong" | "notNumber" | "badLength" | "outOfRange";

export interface FieldState {
  picked: readonly number[];
  other: boolean;
  text: TextState;
}

const admitsText = (question: UserInputQuestion) =>
  question.kind !== "confirm" &&
  (!question.options || question.allowsOther || question.secret);

const INTEGER = /^[+-]?\d+$/u;
const NUMBER = /^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/u;
const I64 = 2n ** 63n;

// Must match the native number grammar (`limits.rs`).
export function parseAnswerNumber(
  kind: "number" | "integer",
  text: string,
): bigint | number | null {
  if (kind === "integer") {
    if (!INTEGER.test(text)) return null;
    const value = BigInt(text);
    return value >= -I64 && value < I64 ? value : null;
  }
  const value = NUMBER.test(text) ? Number(text) : NaN;
  return Number.isFinite(value) ? value : null;
}

const compare = (value: bigint | number, bound: number) =>
  typeof value === "bigint" && Number.isInteger(bound)
    ? Math.sign(Number(value - BigInt(bound)))
    : Math.sign(Number(value) - bound);

const within = (count: number, min?: number, max?: number) =>
  (min === undefined || count >= min) && (max === undefined || count <= max);

export function textState(
  question: UserInputQuestion,
  text: string,
): TextState {
  if (utf8ByteLength(text) > USER_INPUT_TEXT_BYTES) return "tooLong";
  const trimmed = text.trim();
  if (trimmed === "") return "empty";
  if (question.allowsOther) return "ok";
  const limits = question.limits ?? {};
  if (!within([...text].length, limits.minLength, limits.maxLength)) {
    return "badLength";
  }
  if (question.kind !== "number" && question.kind !== "integer") return "ok";
  const value = parseAnswerNumber(question.kind, trimmed);
  if (value === null) return "notNumber";
  const below =
    limits.minimum !== undefined && compare(value, limits.minimum) < 0;
  const above =
    limits.maximum !== undefined && compare(value, limits.maximum) > 0;
  return below || above ? "outOfRange" : "ok";
}

export const itemsOk = (question: UserInputQuestion, field: FieldState) =>
  !question.multiSelect ||
  within(
    field.picked.length,
    question.limits?.minItems,
    question.limits?.maxItems,
  );

export function initialField(question: UserInputQuestion): FieldState {
  return {
    picked: [],
    other: !question.options,
    text: textState(question, question.initialText ?? ""),
  };
}

export const isAnswered = (question: UserInputQuestion, field: FieldState) =>
  field.picked.length > 0 ||
  (field.other && admitsText(question) && field.text === "ok");

export const isSendable = (question: UserInputQuestion, field: FieldState) =>
  (!field.other ||
    field.text === "ok" ||
    field.text === "empty" ||
    !admitsText(question)) &&
  (!isAnswered(question, field) || itemsOk(question, field));

function span(min?: number, max?: number) {
  if (min !== undefined && max !== undefined) {
    return min === max ? `exactly ${min}` : `from ${min} to ${max}`;
  }
  return min !== undefined ? `at least ${min}` : `at most ${max}`;
}

function textProblem(
  textState: TextState,
  limits: NonNullable<UserInputQuestion["limits"]>,
) {
  if (textState === "tooLong")
    return `Too long to send: answers are limited to ${USER_INPUT_TEXT_BYTES.toLocaleString("en-US")} bytes.`;
  if (textState === "notNumber") return "Enter a number.";
  if (textState === "badLength")
    return `Enter ${span(limits.minLength, limits.maxLength)} characters.`;
  if (textState === "outOfRange")
    return `Enter a number ${span(limits.minimum, limits.maximum)}.`;
  return undefined;
}

const INPUT_MODES: Partial<
  Record<UserInputQuestion["kind"], "decimal" | "numeric">
> = {
  number: "decimal",
  integer: "numeric",
};

export function UserInputField({
  question,
  index,
  name,
  field,
  pending,
  active = true,
  headerShown = false,
  textRef,
  onChange,
}: {
  question: UserInputQuestion;
  index: number;
  name: string;
  field: FieldState;
  pending: boolean;
  active?: boolean;
  headerShown?: boolean;
  textRef: (input: HTMLInputElement | HTMLTextAreaElement | null) => void;
  onChange: (next: FieldState) => void;
}) {
  const [filter, setFilter] = useState("");
  const problemId = `${name}-problem`;
  const limits = question.limits ?? {};
  const textAllowed = admitsText(question);
  const textIssue =
    field.other && textAllowed ? textProblem(field.text, limits) : undefined;
  const problem =
    textIssue ??
    (isAnswered(question, field) && !itemsOk(question, field)
      ? `Choose ${span(limits.minItems, limits.maxItems)} options.`
      : undefined);
  const label = question.header || question.question || `Question ${index + 1}`;
  const choose = (at: number) =>
    onChange(
      question.multiSelect
        ? {
            ...field,
            picked: field.picked.includes(at)
              ? field.picked.filter((value) => value !== at)
              : [...field.picked, at],
          }
        : { ...field, picked: [at], other: false },
    );
  const chooseOther = (on: boolean) =>
    onChange({
      ...field,
      other: on,
      picked: question.multiSelect || !on ? field.picked : [],
    });
  const multiline = question.kind === "multiline";
  const localInputRef = useRef<HTMLInputElement | HTMLTextAreaElement | null>(
    null,
  );
  const dictationAllowed =
    textAllowed &&
    !question.secret &&
    question.kind !== "number" &&
    question.kind !== "integer";
  const applyText = (v: string) =>
    onChange({
      ...field,
      text: textState(question, v),
      other: field.other || (!!question.options && v !== ""),
      picked:
        question.options && v !== "" && !question.multiSelect
          ? []
          : field.picked,
    });
  const Field = (multiline ? "textarea" : "input") as ElementType;
  const textField = textAllowed ? (
    <div
      className={
        question.options
          ? "acp-user-input__other-input"
          : "acp-user-input__text-wrap"
      }
    >
      <Field
        ref={(n: HTMLInputElement | HTMLTextAreaElement | null) => {
          localInputRef.current = n;
          textRef(n);
        }}
        className={
          question.options
            ? "acp-user-input__text acp-user-input__text--inline"
            : "acp-user-input__text"
        }
        aria-label={`${question.options ? "Other answer" : "Answer"}: ${label}`}
        placeholder={
          question.options
            ? "Other (write your answer)"
            : question.secret
              ? "Enter value"
              : "Write your answer"
        }
        autoComplete="off"
        spellCheck={false}
        defaultValue={question.initialText}
        disabled={pending}
        aria-invalid={textIssue ? true : undefined}
        aria-describedby={textIssue ? problemId : undefined}
        rows={multiline ? 6 : undefined}
        type={multiline ? undefined : question.secret ? "password" : "text"}
        inputMode={multiline ? undefined : INPUT_MODES[question.kind]}
        onClick={() => question.options && !field.other && chooseOther(true)}
        onInput={(e: { currentTarget: { value: string } }) =>
          applyText(e.currentTarget.value)
        }
      />
      {dictationAllowed && (
        <LazyFieldMic
          text={question.initialText ?? ""}
          onTextChange={(v) => {
            if (localInputRef.current) localInputRef.current.value = v;
            applyText(v);
          }}
          scope={`ui-${index}`}
          suspended={pending}
          inputRef={localInputRef}
          singleLine={!multiline}
        />
      )}
    </div>
  ) : null;
  const choiceType = question.multiSelect ? "checkbox" : "radio";
  const choiceRow = (
    checked: boolean,
    onSelect: () => void,
    text: string,
    title?: string,
    description?: string,
    key?: string,
  ) => (
    <label
      key={key}
      className="acp-user-input__option acp-permission-prompt__option"
    >
      <input
        type={choiceType}
        name={name}
        checked={checked}
        onChange={onSelect}
      />
      <span>
        <b title={title}>{renderInlineCode(text)}</b>
        {description ? <span>{renderInlineCode(description)}</span> : null}
      </span>
    </label>
  );
  const filterText = filter.toLocaleLowerCase();
  return (
    <fieldset
      className="acp-user-input__question"
      disabled={pending}
      hidden={!active}
      data-question-active={active ? "true" : undefined}
    >
      <legend className={headerShown ? "sr-only" : undefined}>
        {question.header || `Question ${index + 1}`}
        {question.optional ? <span> (optional)</span> : null}
      </legend>
      {!headerShown && question.question ? (
        <p>{renderInlineCode(question.question)}</p>
      ) : null}
      {question.options && question.options.length > 8 ? (
        <input
          type="search"
          className="acp-user-input__text"
          aria-label={`Filter options: ${label}`}
          placeholder="Type to filter"
          maxLength={256}
          value={filter}
          onInput={(event) =>
            setFilter(event.currentTarget.value.slice(0, 256))
          }
        />
      ) : null}
      {question.options ? (
        <div className="acp-user-input__options">
          {question.options.map((option, at) =>
            option.label.toLocaleLowerCase().includes(filterText)
              ? choiceRow(
                  field.picked.includes(at),
                  () => choose(at),
                  option.label,
                  option.label,
                  option.description,
                  option.label,
                )
              : null,
          )}
          {textField ? (
            <div
              className="acp-user-input__option acp-user-input__other-row acp-permission-prompt__option"
              data-other-row="true"
            >
              <input
                type={choiceType}
                name={name}
                aria-label="Other"
                checked={field.other}
                onChange={() => {
                  const next = question.multiSelect ? !field.other : true;
                  chooseOther(next);
                  if (next) localInputRef.current?.focus();
                }}
              />
              {textField}
            </div>
          ) : null}
        </div>
      ) : (
        textField
      )}
      {problem ? (
        <p id={problemId} className="acp-user-input__too-long">
          {problem}
        </p>
      ) : null}
    </fieldset>
  );
}
