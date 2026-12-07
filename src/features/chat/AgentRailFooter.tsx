import { useEffect } from "react";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";
import { loadNativeListen } from "../../ports/nativeEvents";

export interface RailProviderQuotas {
  claude?: number | null;
  codex?: number | null;
  antigravity?: number | null;
}

const providerPct = (q: unknown, prefix: string): number | null => {
  if (!Array.isArray(q)) return null;
  let m = -1;
  for (const r of q) {
    const id = typeof r?.harnessId === "string" ? r.harnessId : "";
    if (id !== prefix && !id.startsWith(`${prefix}-`)) continue;
    if (r.limitReached) return 100;
    for (const w of r.windows ?? []) m = Math.max(m, w?.usedPercent ?? -1);
  }
  return m < 0 ? null : Math.min(100, Math.round(m));
};

const readProviderQuotas = (d: unknown): RailProviderQuotas => {
  const q = Array.isArray(d) ? d : (d as { quotas?: unknown } | null)?.quotas;
  return {
    claude: providerPct(q, "claude-code"),
    codex: providerPct(q, "codex"),
    antigravity: providerPct(q, "antigravity"),
  };
};

/** Headless rail footer subscriber for local host name and Claude Code / Codex quota %. */
export function AgentRailTelemetry({
  onHost,
  onQuotas,
}: {
  onHost: (name: string) => void;
  onQuotas: (quotas: RailProviderQuotas) => void;
}) {
  useEffect(() => {
    const onUsage = (e: Event) =>
      onQuotas(readProviderQuotas((e as CustomEvent).detail));
    addEventListener("sage:usage", onUsage);
    let alive = true;
    let off: (() => void) | undefined;
    if (isTauriRuntime()) {
      const noop = () => undefined;
      void invokeNative<{ hostName?: string }>("get_local_host_info").then(
        (r) => alive && r?.hostName && onHost(r.hostName),
        noop,
      );
      void invokeNative<{ quotas?: unknown }>("get_acp_provider_usage").then(
        (r) => alive && onQuotas(readProviderQuotas(r?.quotas)),
        noop,
      );
      void loadNativeListen()
        .then((listen) =>
          listen("provider-usage-changed-v1", (e) =>
            dispatchEvent(new CustomEvent("sage:usage", { detail: e.payload })),
          ).then((u) => {
            if (alive) off = u;
            else void Promise.resolve().then(u).catch(noop);
          }, noop),
        )
        .catch(() => {});
    }
    return () => {
      alive = false;
      const stop = off;
      off = undefined;
      if (stop)
        void Promise.resolve()
          .then(stop)
          .catch(() => undefined);
      removeEventListener("sage:usage", onUsage);
    };
  }, [onHost, onQuotas]);
  return null;
}
