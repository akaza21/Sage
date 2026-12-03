import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from "react";
import { useWorkbenchStore } from "../../app/store";
import type {
  ProviderUsageSummary,
  QuotaWindowSummary,
} from "../../domain/acpUsage";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { acpProviderUsageDesktop } from "../../services/acpProviderUsageDesktop";
import { MenuPopover } from "../../ui/MenuPopover";
import { Laptop, RefreshCw } from "../../ui/leanIcons";
import {
  ensureHarnessSignInChecked,
  harnessSignInRevision,
  harnessSignInStatus,
  harnessSupportsSignIn,
  startHarnessSignIn,
  subscribeHarnessSignIn,
} from "../harness/harnessSignIn";
import { useAgentSettingsState } from "../settings/agentSettingsState";

const C = 113.1;
const USAGE_EVENT = "sage:usage";
const NAMES = { "claude-code": "Claude Code", codex: "Codex" } as const;
const IDS = Object.keys(NAMES) as UsageProviderId[];
const BADGE: Record<string, string> = {
  signedIn: "Signed in",
  signedOut: "Signed out",
  checking: "Checking…",
  refused: "Sign-in needed",
};

const tone = (p: number) =>
  p >= 85 ? "ur-bad" : p >= 60 ? "ur-warn" : "ur-ok";

function windowTitle({ label, windowMinutes: m }: QuotaWindowSummary): string {
  const span =
    m === 10_080
      ? "weekly"
      : !(m % 1_440)
        ? `${m / 1_440}-day`
        : !(m % 60)
          ? `${m / 60}-hour`
          : `${m}-minute`;
  return `${label ? `${label} ${span}` : span[0].toUpperCase() + span.slice(1)} limit`;
}

function resetText(at: number) {
  const m = Math.round((at - Date.now()) / 6e4);
  if (m <= 1) return "Resets soon";
  if (m < 60) return `Resets in ${m}m`;
  const date = new Date(at);
  const sameDay = date.toDateString() === new Date().toDateString();
  const fmt = (weekday?: "short") =>
    date.toLocaleString(undefined, {
      weekday,
      hour: "numeric",
      minute: "2-digit",
    });
  return `Resets ${
    m < 1440 && sameDay
      ? `in ${Math.floor(m / 60)}h${m % 60 ? ` ${m % 60}m` : ""} (${fmt()})`
      : fmt(sameDay ? undefined : "short")
  }`;
}

export type UsageProviderId = keyof typeof NAMES;

/** Focused Claude Code & Codex quota and sign-in summary. */
export function ProviderUsageRings({
  providerId,
  onClose,
}: {
  providerId?: UsageProviderId;
  onClose?: () => void;
}) {
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const visibleIds = providerId ? ([providerId] as const) : IDS;
  useSyncExternalStore(subscribeHarnessSignIn, harnessSignInRevision);
  const [data, setData] = useState<ProviderUsageSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const alive = useRef(true);

  const read = (refresh: boolean) => {
    ensureHarnessSignInChecked(IDS);
    if (!isTauriRuntime()) return;
    void acpProviderUsageDesktop.read(refresh).then(
      (next) => {
        if (!alive.current) return;
        setData(next);
        setBusy(false);
        dispatchEvent(new CustomEvent(USAGE_EVENT, { detail: next.quotas }));
      },
      (e: unknown) =>
        alive.current &&
        (setErr((e as Error)?.message ?? String(e)), setBusy(false)),
    );
  };

  useEffect(() => {
    alive.current = true;
    const onUsage = (e: Event) => {
      const next = (e as CustomEvent<ProviderUsageSummary | unknown[]>).detail;
      if (alive.current && next && !Array.isArray(next)) {
        setData(next);
        setBusy(false);
      }
    };
    addEventListener(USAGE_EVENT, onUsage);
    read(false);
    read(true);
    return () => {
      alive.current = false;
      removeEventListener(USAGE_EVENT, onUsage);
    };
  }, []);

  return (
    <section className="ur-sec" aria-label="Provider usage">
      {err && <p className="composer__harness-error">{err}</p>}
      <div className="ur-list">
        {visibleIds.map((id) => {
          const h = harnesses.find((item) => item.id === id);
          const q = data?.quotas.find(
            ({ harnessId: k }) => k === id || k.startsWith(`${id}-`),
          );
          const signIn = harnessSignInStatus(id).state;
          const available = h?.installState === "available";
          const needsSignIn = signIn === "signedOut" || signIn === "refused";
          const badge = q?.plan ? `${q.plan} plan` : BADGE[signIn];
          const windows = q?.windows ?? [];
          const emptyText =
            !available && h
              ? "Not installed"
              : needsSignIn
                ? "Sign in to track usage"
                : `Signed in · ${busy || !data ? "Checking usage…" : "Refresh to check usage"}`;
          const canSignIn = available && needsSignIn;
          return (
            <div key={id} className="ur-provider">
              <div className="ur-hd">
                <div className="ur-top">
                  <span className="ur-ttl">{h?.name ?? NAMES[id]}</span>
                  {badge && (
                    <span className="ur-bdg" data-state={signIn}>
                      {badge}
                    </span>
                  )}
                </div>
                <div className="ur-hd-actions">
                  <button
                    type="button"
                    className="ur-ref"
                    aria-label="Refresh provider usage"
                    disabled={busy}
                    onClick={() => (setBusy(true), setErr(null), read(true))}
                  >
                    <RefreshCw size={12} aria-hidden />
                  </button>
                  <button
                    type="button"
                    className="ur-act"
                    onClick={() => {
                      if (canSignIn && harnessSupportsSignIn(id)) {
                        void startHarnessSignIn(id);
                        return;
                      }
                      onClose?.();
                      useAgentSettingsState.getState().open("Harnesses");
                    }}
                  >
                    {canSignIn ? "Sign in" : "Manage"}
                  </button>
                </div>
              </div>
              {windows.length ? (
                <ul className="ur-windows">
                  {windows.map((w) => {
                    const pct = Math.max(
                      0,
                      Math.min(100, Math.round(w.usedPercent)),
                    );
                    return (
                      <li
                        key={`${w.label}:${w.windowMinutes}`}
                        className="ur-card"
                      >
                        <div className={`ur-ring ur-ring--sm ${tone(pct)}`}>
                          <svg
                            width={32}
                            height={32}
                            viewBox="0 0 44 44"
                            aria-hidden
                          >
                            <circle className="ur-trk" cx={22} cy={22} r={18} />
                            <circle
                              className="ur-fill"
                              cx={22}
                              cy={22}
                              r={18}
                              strokeDasharray={C}
                              strokeDashoffset={C * (1 - pct / 100)}
                            />
                          </svg>
                        </div>
                        <div className="ur-meta">
                          <div className="ur-win-row">
                            <span className="ur-win-title">
                              {windowTitle(w)}
                            </span>
                            <span className="ur-win-left">{`${100 - pct}% left`}</span>
                          </div>
                          {w.resetsAtMs && (
                            <span className="ur-sub">
                              {resetText(w.resetsAtMs)}
                            </span>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <div className="ur-card">
                  <span className="ur-sub">{emptyText}</span>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function railPopover(
  p: {
    menuId?: string;
    triggerRef: RefObject<HTMLElement | null>;
    onClose: () => void;
  },
  ariaLabel: string,
  kind: string,
  body: ReactNode,
) {
  const cls = `rail-${kind}-popover`;
  return (
    <MenuPopover
      open
      focusStrategy="none"
      id={p.menuId || cls}
      triggerRef={p.triggerRef}
      ariaLabel={ariaLabel}
      className={`rail-popover ${cls}`}
      positionAt={(el) => {
        const rect = (n: Element) => n.getBoundingClientRect();
        const a = rect(p.triggerRef.current!);
        return {
          left: a.right + 8,
          top: Math.max(8, a.bottom - rect(el).height),
        };
      }}
      onDismiss={p.onClose}
    >
      {body}
    </MenuPopover>
  );
}

/** Rail footer popover displaying Claude Code or Codex quotas & sign-in state. */
export function ProviderUsagePopover(props: {
  menuId?: string;
  providerId?: UsageProviderId;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return railPopover(
    props,
    `${props.providerId ? NAMES[props.providerId] : "Provider"} usage and sign-in`,
    "usage",
    <ProviderUsageRings
      providerId={props.providerId}
      onClose={props.onClose}
    />,
  );
}

/** Rail footer popover displaying the active local host name. */
export function LocalHostPopover(props: {
  menuId?: string;
  hostName: string;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return railPopover(
    props,
    `${props.hostName} local host`,
    "host",
    <div className="rail-host-popover__card">
      <Laptop size={16} aria-hidden />
      <div className="rail-host-popover__meta">
        <strong className="rail-host-popover__name">{props.hostName}</strong>
        <span className="rail-host-popover__sub">
          Local · Sessions run on this machine
        </span>
      </div>
    </div>,
  );
}
