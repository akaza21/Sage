import {
  boundedIdentifier as safeIdentifier,
  decimalU64Counter,
  isRecord,
  safeOrdinal,
} from "../domain/guards";
import { utf8ByteLength } from "../domain/text";

export function safeCounter(value: unknown, allowZero: boolean): string | null {
  return decimalU64Counter(value, { allowZero });
}

export { isRecord, safeIdentifier, safeOrdinal };

export function isOneOf<const Value extends string>(
  value: unknown,
  allowed: readonly Value[],
): value is Value {
  return typeof value === "string" && allowed.includes(value as Value);
}

export function safeText(value: unknown, maximumBytes: number): string | null {
  return typeof value === "string" && utf8ByteLength(value) <= maximumBytes
    ? value
    : null;
}

export function safeMessage(value: unknown): string | null {
  if (typeof value !== "string" || value.length === 0 || value.length > 8192) {
    return null;
  }
  return utf8ByteLength(value) <= 8192 ? value : null;
}

export function safeTimestamp(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value)
    ? value
    : null;
}

export function safeNullableIdentifier(
  value: unknown,
): string | null | undefined {
  return value === null ? null : (safeIdentifier(value) ?? undefined);
}

export function safeNullableCounter(
  value: unknown,
  allowZero: boolean,
): string | null | undefined {
  return value === null ? null : (safeCounter(value, allowZero) ?? undefined);
}

export function safeNullableText(
  value: unknown,
  maximumBytes: number,
): string | null | undefined {
  return value === null ? null : (safeText(value, maximumBytes) ?? undefined);
}

export function safeInt(
  value: unknown,
  min: number,
  max: number,
): number | null {
  return typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= min &&
    value <= max
    ? value
    : null;
}

export function safeList<T>(
  value: unknown,
  max: number,
  decode: (entry: unknown) => T | null,
): T[] | null {
  if (!Array.isArray(value) || value.length > max) return null;
  const out: T[] = [];
  for (const entry of value) {
    const decoded = decode(entry);
    if (decoded === null) return null;
    out.push(decoded);
  }
  return out;
}

export function safeIds<const Keys extends readonly string[]>(
  value: Record<string, unknown>,
  keys: Keys,
): Record<Keys[number], string> | null {
  const out = {} as Record<Keys[number], string>;
  for (const key of keys) {
    const id = safeIdentifier(value[key]);
    if (!id) return null;
    out[key as Keys[number]] = id;
  }
  return out;
}

export function safeTurnTimes(value: Record<string, unknown>): {
  createdAt: number;
  updatedAt: number;
  terminalAt: number | null;
} | null {
  const createdAt = safeTimestamp(value.createdAt);
  const updatedAt = safeTimestamp(value.updatedAt);
  const terminalAt =
    value.terminalAt === null ? null : safeTimestamp(value.terminalAt);
  return createdAt === null ||
    updatedAt === null ||
    (terminalAt === null && value.terminalAt !== null)
    ? null
    : { createdAt, updatedAt, terminalAt };
}

export function safeOptionalList<T>(
  value: unknown,
  max: number,
  decode: (entry: unknown) => T | null,
): T[] | undefined | null {
  return value === undefined || value === null
    ? undefined
    : safeList(value, max, decode);
}
