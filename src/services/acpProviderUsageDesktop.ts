import type { ProviderUsageSummary } from "../domain/acpUsage";
import { invokeAcp } from "./acpDesktopCommand";
import { isRecord } from "./acpDesktopGuards";

export function decodeProviderUsageSummary(
  value: unknown,
): ProviderUsageSummary | null {
  return isRecord(value) &&
    Array.isArray(value.quotas) &&
    value.quotas.length <= 32 &&
    Array.isArray(value.providers) &&
    value.providers.length <= 32 &&
    value.quotas.every(
      (q) =>
        isRecord(q) &&
        typeof q.harnessId === "string" &&
        !!q.harnessId &&
        Array.isArray(q.windows),
    ) &&
    value.providers.every(
      (p) =>
        isRecord(p) &&
        typeof p.providerId === "string" &&
        !!p.providerId &&
        isRecord(p.day) &&
        isRecord(p.week),
    )
    ? (value as unknown as ProviderUsageSummary)
    : null;
}

async function go(cmd: string, req?: Record<string, unknown>) {
  const s = decodeProviderUsageSummary(await invokeAcp(cmd, req));
  if (s) return s;
  throw new Error("Bad usage.");
}

export const acpProviderUsageDesktop = {
  read: (refresh = false): Promise<ProviderUsageSummary> =>
    go("get_acp_provider_usage", refresh ? { refresh: true } : undefined),
  setBudget: (req: {
    providerId: string;
    dailyUsdCap: number | null;
    weeklyUsdCap: number | null;
  }): Promise<ProviderUsageSummary> => go("set_acp_provider_spend_budget", req),
};
