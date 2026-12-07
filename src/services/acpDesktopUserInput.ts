import {
  USER_INPUT_MAX_OPTIONS,
  USER_INPUT_MAX_QUESTIONS,
  USER_INPUT_TEXT_BYTES,
  type UserInputKind,
  type UserInputLimits,
  type UserInputOption,
  type UserInputQuestion,
  type UserInputRequest,
  type UserInputUrl,
} from "../domain/acp/acpPermission";
import {
  isRecord,
  safeInt,
  safeList,
  safeOptionalList,
  safeText,
} from "./acpDesktopGuards";

const MAX_AUTO_RESOLUTION_MS = 24 * 60 * 60 * 1000;
const KINDS: readonly UserInputKind[] = [
  "text",
  "multiline",
  "number",
  "integer",
  "boolean",
  "choice",
  "confirm",
];

function safeOption(value: unknown): UserInputOption | null {
  if (!isRecord(value)) return null;
  const label = safeText(value.label, 256);
  const description = safeText(value.description, 1024);
  return label && description !== null ? { label, description } : null;
}

function safeLimits(value: unknown): UserInputLimits | null | undefined {
  if (value === undefined) return undefined;
  if (!isRecord(value)) return null;
  return Object.entries(value).every(([key, limit]) =>
    /^m(in|ax)(Length|Items)$/u.test(key)
      ? Number.isSafeInteger(limit) && (limit as number) >= 0
      : /^m(in|ax)imum$/u.test(key) && Number.isFinite(limit),
  )
    ? (value as UserInputLimits)
    : null;
}

const flag = (value: unknown) =>
  value === undefined ? false : typeof value === "boolean" ? value : null;

function safeQuestion(value: unknown): UserInputQuestion | null {
  if (!isRecord(value)) return null;
  const id = safeText(value.id, 128);
  const header = safeText(value.header, 256);
  const question = safeText(value.question, 2048);
  const kind = (value.kind ?? "text") as UserInputKind;
  const flags = [
    flag(value.allowsOther),
    flag(value.secret),
    flag(value.multiSelect),
    flag(value.optional),
  ];
  const initialText =
    value.initialText === undefined
      ? undefined
      : safeText(value.initialText, USER_INPUT_TEXT_BYTES);
  const limits = safeLimits(value.limits);
  if (
    !id ||
    header === null ||
    question === null ||
    !KINDS.includes(kind) ||
    flags.includes(null) ||
    initialText === null ||
    limits === null
  ) {
    return null;
  }
  const [allowsOther, secret, multiSelect, optional] = flags as boolean[];
  const base: UserInputQuestion = {
    id,
    header,
    question,
    allowsOther,
    secret,
    kind,
    multiSelect,
    optional,
    ...(initialText === undefined ? {} : { initialText }),
    ...(limits === undefined ? {} : { limits }),
  };
  const options = safeOptionalList(
    value.options,
    USER_INPUT_MAX_OPTIONS,
    safeOption,
  );
  if (options === null) return null;
  return options ? { ...base, options } : base;
}

function safeUrl(value: unknown): UserInputUrl | null | undefined {
  if (value === undefined || value === null) return null;
  if (!isRecord(value)) return undefined;
  const url = safeText(value.url, 2048);
  const host = safeText(value.host, 256);
  // The native side sends the normalized link, which is printable ASCII.
  return url && host && /^https?:\/\/[\x21-\x7e]+$/iu.test(url)
    ? { url, host }
    : undefined;
}

/**
 * Decodes the native question contract. `null` means the item carries no
 * questions; `undefined` means the value is malformed and the item must be
 * refused. A link request carries no questions; any other carries some.
 */
export function safeUserInputRequest(
  value: unknown,
): UserInputRequest | null | undefined {
  if (value === undefined || value === null) return null;
  if (!isRecord(value)) return undefined;
  const questions = safeList(
    value.questions,
    USER_INPUT_MAX_QUESTIONS,
    safeQuestion,
  );
  const url = safeUrl(value.url);
  if (
    !questions ||
    url === undefined ||
    (url === null) === (questions.length === 0)
  )
    return undefined;
  const request: UserInputRequest = {
    questions,
    ...(url ? { url } : {}),
  };
  const window = value.autoResolutionMs;
  if (window === undefined || window === null) return request;
  const clamped = safeInt(window, 0, Number.MAX_SAFE_INTEGER);
  return clamped !== null
    ? {
        ...request,
        autoResolutionMs: Math.min(clamped, MAX_AUTO_RESOLUTION_MS),
      }
    : undefined;
}
