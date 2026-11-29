import { useEffect } from "react";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";

const maxQuota = (q: unknown): number | null => {
  if (!Array.isArray(q)) return null;
  let m = -1;
  for (const r of q) {
    if (!/^c(?:laude-code|odex)/.test(r?.harnessId ?? "")) continue;
    if (r.limitReached) return 100;
    for (const w of r.windows ?? []) m = Math.max(m, w?.usedPercent ?? -1);
  }
  return m < 0 ? null : Math.min(100, Math.round(m));
};

/** Headless rail footer subscriber for local host name and Claude Code / Codex quota %. */
export function AgentRailTelemetry({
  onHost,
  onQuota,
}: {
  onHost: (name: string) => void;
  onQuota: (pct: number | null) => void;
}) {
  useEffect(() => {
    const onUsage = (e: Event) => onQuota(maxQuota((e as CustomEvent).detail));
    addEventListener("sage:usage", onUsage);
    let alive = true;
    if (isTauriRuntime()) {
      const noop = () => undefined;
      void invokeNative<{ hostName?: string }>("get_local_host_info").then(
        (r) => alive && r?.hostName && onHost(r.hostName),
        noop,
      );
      void invokeNative<{ quotas?: unknown }>("get_acp_provider_usage").then(
        (r) => alive && onQuota(maxQuota(r?.quotas)),
        noop,
      );
    }
    return () => {
      alive = false;
      removeEventListener("sage:usage", onUsage);
    };
  }, [onHost, onQuota]);
  return null;
}
