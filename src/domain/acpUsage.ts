import type {
  ProjectGeneration,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageProjectId,
} from "./acp";

export interface AcpUsageRequest {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  chatId: SageChatId;
  sessionId: SageAgentSessionId;
  runtimeEpoch: RuntimeEpoch;
}

export interface UsageWindow {
  label: string | null;
  usedPercent: number;
  windowMinutes: number | null;
  /** Unix seconds. */
  resetsAt: number | null;
}

export interface SessionSpend {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  totalTokens: number;
  /** US dollars at the harness's own prices. */
  costUsd: number | null;
}

export interface UsageSnapshot {
  plan: string | null;
  limitReached: boolean;
  windows: UsageWindow[];
  session: SessionSpend | null;
  remainingCredits?: number;
}

export type AcpUsageState =
  | { kind: "unsupported" | "offline" | "unavailable" }
  | { kind: "usage"; snapshot: UsageSnapshot };

export interface QuotaWindowSummary {
  label?: string | null;
  windowMinutes: number;
  usedPercent: number;
  resetsAtMs: number | null;
  updatedAtMs: number;
}

export interface HarnessQuotaSummary {
  harnessId: string;
  plan: string | null;
  limitReached: boolean;
  remainingCredits?: number;
  updatedAtMs: number;
  windows: QuotaWindowSummary[];
}

export interface SpendWindowTotals {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  totalTokens: number;
  costUsd: number;
  turnCount: number;
}

export interface ProviderSpendSummary {
  providerId: string;
  label: string;
  harnesses: string[];
  day: SpendWindowTotals;
  week: SpendWindowTotals;
  dailyUsdCap: number | null;
  weeklyUsdCap: number | null;
  lastRecordedAtMs: number;
}

export interface ProviderUsageSummary {
  quotas: HarnessQuotaSummary[];
  providers: ProviderSpendSummary[];
  updatedAtMs: number;
}
