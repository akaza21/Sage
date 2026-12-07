import type { ProviderUsageSummary } from "../domain/acp/acpUsage";
import { invokeAcp } from "./acpDesktopCommand";
import { isRecord, safeText } from "./acpDesktopGuards";

export function decodeProviderUsageSummary(
  value: unknown,
): ProviderUsageSummary | null {
  const list = (
    items: unknown,
    check: (item: Record<string, unknown>) => boolean,
  ) =>
    Array.isArray(items) &&
    items.length <= 32 &&
    items.every((item) => isRecord(item) && check(item));
  return isRecord(value) &&
    list(
      value.quotas,
      (q) => !!safeText(q.harnessId, 128) && Array.isArray(q.windows),
    ) &&
    list(
      value.providers,
      (p) =>
        !!safeText(p.providerId, 128) && isRecord(p.day) && isRecord(p.week),
    )
    ? (value as unknown as ProviderUsageSummary)
    : null;
}

export const acpProviderUsageDesktop = {
  read: async (refresh = false): Promise<ProviderUsageSummary> => {
    const s = decodeProviderUsageSummary(
      await invokeAcp(
        "get_acp_provider_usage",
        refresh ? { refresh: true } : undefined,
      ),
    );
    if (s) return s;
    throw new Error("Bad usage.");
  },
};
