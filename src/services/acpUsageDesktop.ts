import type { AcpUsageRequest, AcpUsageState } from "../domain/acp/acpUsage";
import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { isOneOf, isRecord, safeText } from "./acpDesktopGuards";

const bounded = (v: unknown, max: number): v is number =>
  Number.isSafeInteger(v) && (v as number) >= 0 && (v as number) <= max;
const nullable = (v: unknown, max: number) => v === null || bounded(v, max);

const okWin = (v: unknown) =>
  isRecord(v) &&
  (v.label === null || safeText(v.label, 128)) &&
  bounded(v.usedPercent, 100) &&
  nullable(v.windowMinutes, 0xffff_ffff) &&
  nullable(v.resetsAt, 253_402_300_799);

const SESSION_KEYS = [
  "inputTokens",
  "outputTokens",
  "cacheReadTokens",
  "cacheWriteTokens",
  "totalTokens",
] as const;

const nonNeg = (v: unknown): v is number =>
  typeof v === "number" && Number.isFinite(v) && v >= 0;

const okSession = (v: unknown) =>
  v === null ||
  (isRecord(v) &&
    SESSION_KEYS.every((k) => bounded(v[k], Number.MAX_SAFE_INTEGER)) &&
    (v.costUsd === null || nonNeg(v.costUsd)));

export function decodeUsageState(v: unknown): AcpUsageState | null {
  if (!isRecord(v)) return null;
  if (isOneOf(v.kind, ["unsupported", "offline", "unavailable"] as const))
    return { kind: v.kind };
  const s = v.snapshot;
  const c = isRecord(s) ? s.remainingCredits : null;
  return v.kind === "usage" &&
    isRecord(s) &&
    (s.plan === null || safeText(s.plan, 128)) &&
    typeof s.limitReached === "boolean" &&
    Array.isArray(s.windows) &&
    s.windows.length <= 8 &&
    s.windows.every(okWin) &&
    okSession(s.session) &&
    (c === undefined || nonNeg(c))
    ? ({
        kind: "usage",
        snapshot: {
          plan: s.plan,
          limitReached: s.limitReached,
          windows: s.windows,
          session: s.session,
          ...(c === undefined ? {} : { remainingCredits: c }),
        },
      } as AcpUsageState)
    : null;
}

export const acpUsageDesktop = {
  async read(request: AcpUsageRequest): Promise<AcpUsageState> {
    const state = decodeUsageState(await invokeAcp("get_acp_usage", request));
    if (!state)
      throw new AcpDesktopError({
        kind: "internal",
        message: "Usage returned an invalid bounded response.",
      });
    return state;
  },
};
