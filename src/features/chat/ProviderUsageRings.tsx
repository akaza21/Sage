import { useEffect, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { ProviderUsageSummary } from "../../domain/acpUsage";
import { errorMessage } from "../../domain/errors";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { RefreshCw } from "../../ui/leanIcons";

type WinMode = "session" | "weekly";
const C = 113.1;
const loadUsage = () =>
  import("../../services/acpProviderUsageDesktop").then(
    (m) => m.acpProviderUsageDesktop,
  );
const compact = new Intl.NumberFormat(undefined, {
  notation: "compact",
  maximumFractionDigits: 1,
});
const usd = (n: number) => `$${n.toFixed(n > 0 && n < 1 ? 3 : 2)}`;
const tone = (p: number) =>
  p >= 85 ? "ur-bad" : p >= 60 ? "ur-warn" : "ur-ok";

function resetText(at: number) {
  const m = Math.round((at - Date.now()) / 6e4);
  return m <= 1
    ? "Resets soon"
    : m < 60
      ? `Resets in ${m}m`
      : m < 1_440
        ? `Resets in ${Math.floor(m / 60)}h${m % 60 ? ` ${m % 60}m` : ""}`
        : `Resets ${new Date(at).toLocaleDateString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" })}`;
}

function Ring({ pct, txt, cls }: { pct: number; txt: string; cls: string }) {
  const p = Math.max(0, Math.min(100, pct));
  return (
    <div className={`ur-ring ${cls}`}>
      <svg width={48} height={48} viewBox="0 0 44 44" aria-hidden="true">
        <circle className="ur-trk" cx={22} cy={22} r={18} />
        <circle
          className="ur-fill"
          cx={22}
          cy={22}
          r={18}
          strokeDasharray={C}
          strokeDashoffset={C * (1 - p / 100)}
        />
      </svg>
      <span className="ur-val">{txt}</span>
    </div>
  );
}

export function ProviderUsageRings() {
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const [mode, setMode] = useState<WinMode>("session");
  const [data, setData] = useState<ProviderUsageSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [editId, setEditId] = useState<string | null>(null);
  const [draft, setDraft] = useState("");

  const read = (alive = () => true) => {
    if (!isTauriRuntime()) return;
    void loadUsage()
      .then((api) => api.read())
      .then(
        (next) => alive() && (setData(next), setBusy(false)),
        (e: unknown) => alive() && (setErr(errorMessage(e)), setBusy(false)),
      );
  };

  useEffect(() => {
    let alive = true;
    read(() => alive);
    return () => {
      alive = false;
    };
  }, []);

  const weekly = mode === "weekly";
  const hasData = Boolean(data?.quotas.length || data?.providers.length);
  return (
    <section className="ur-sec" aria-label="Provider usage">
      <div className="ur-hd">
        <div className="ur-tog" role="group" aria-label="Usage window">
          <button
            type="button"
            aria-pressed={!weekly}
            onClick={() => setMode("session")}
          >
            5h / Today
          </button>
          <button
            type="button"
            aria-pressed={weekly}
            onClick={() => setMode("weekly")}
          >
            Weekly
          </button>
        </div>
        <button
          type="button"
          className="ur-ref"
          aria-label="Refresh provider usage"
          disabled={busy}
          onClick={() => (setBusy(true), setErr(null), read())}
        >
          <RefreshCw size={12} aria-hidden="true" />
        </button>
      </div>
      {err && <p className="composer__harness-error">{err}</p>}
      {hasData && data ? (
        <div className="ur-list">
          {data.quotas.map((q) => {
            const w =
              q.windows.find((x) =>
                weekly ? x.windowMinutes >= 1440 : x.windowMinutes < 1440,
              ) ?? (weekly ? q.windows.at(-1) : q.windows[0]);
            if (!w) return null;
            const pct = Math.round(w.usedPercent);
            const title =
              harnesses.find(
                (h) => h.bindingId === q.harnessId || h.id === q.harnessId,
              )?.name ?? q.harnessId;
            return (
              <div key={q.harnessId} className="ur-card">
                <Ring pct={pct} txt={`${pct}%`} cls={tone(pct)} />
                <div className="ur-meta">
                  <div className="ur-top">
                    <span className="ur-ttl">{title}</span>
                    {q.plan ? <span className="ur-bdg">{q.plan}</span> : null}
                  </div>
                  <span className="ur-sub">
                    {q.limitReached
                      ? "Limit reached"
                      : `${Math.max(0, 100 - pct)}% left`}
                    {w.resetsAtMs ? ` · ${resetText(w.resetsAtMs)}` : ""}
                  </span>
                </div>
              </div>
            );
          })}
          {data.providers.map((p) => {
            const tot = weekly ? p.week : p.day;
            const cap = weekly ? p.weeklyUsdCap : p.dailyUsdCap;
            const pct =
              cap && cap > 0
                ? Math.min(100, Math.round((tot.costUsd / cap) * 100))
                : tot.totalTokens > 0
                  ? 100
                  : 0;
            return (
              <div key={p.providerId} className="ur-card">
                <Ring
                  pct={pct}
                  txt={cap ? `${pct}%` : usd(tot.costUsd)}
                  cls={cap ? tone(pct) : "ur-pay"}
                />
                <div className="ur-meta">
                  <div className="ur-top">
                    <span className="ur-ttl">{p.label}</span>
                    <span className="ur-bdg">{p.harnesses[0]}</span>
                  </div>
                  <span className="ur-sub">
                    {usd(tot.costUsd)}
                    {cap ? ` / ${usd(cap)}` : ""} ·{" "}
                    {compact.format(tot.totalTokens)} tok
                  </span>
                  {editId === p.providerId ? (
                    <form
                      className="ur-form"
                      onSubmit={(e) => {
                        e.preventDefault();
                        const n = Number(draft.trim());
                        const next = Number.isFinite(n) && n > 0 ? n : null;
                        setEditId(null);
                        void loadUsage()
                          .then((api) =>
                            api.setBudget({
                              providerId: p.providerId,
                              dailyUsdCap: weekly ? p.dailyUsdCap : next,
                              weeklyUsdCap: weekly ? next : p.weeklyUsdCap,
                            }),
                          )
                          .then(setData, (ex: unknown) =>
                            setErr(errorMessage(ex)),
                          );
                      }}
                    >
                      <input
                        type="number"
                        step="0.5"
                        min="0"
                        aria-label={`${p.label} USD cap`}
                        value={draft}
                        onChange={(e) => setDraft(e.target.value)}
                        placeholder="USD cap"
                      />
                      <button type="submit">Save</button>
                    </form>
                  ) : (
                    <button
                      type="button"
                      className="ur-cap"
                      onClick={() => (
                        setDraft(cap ? String(cap) : ""),
                        setEditId(p.providerId)
                      )}
                    >
                      {cap ? "Edit cap" : "Set cap"}
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      ) : (
        !busy &&
        !err && (
          <p className="project-empty-copy">Usage appears after a prompt.</p>
        )
      )}
    </section>
  );
}
