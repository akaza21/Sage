import {
  useEffect,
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
const IDS = ["claude-code", "codex"] as const;
const NAMES = ["Claude Code", "Codex"] as const;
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
  if (m < 1440 && sameDay) {
    return `Resets in ${Math.floor(m / 60)}h${m % 60 ? ` ${m % 60}m` : ""} (${date.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })})`;
  }
  return `Resets ${date.toLocaleString(undefined, {
    weekday: sameDay ? undefined : "short",
    hour: "numeric",
    minute: "2-digit",
  })}`;
}

export type UsageProviderId = (typeof IDS)[number];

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
  useSyncExternalStore(
    subscribeHarnessSignIn,
    harnessSignInRevision,
    harnessSignInRevision,
  );
  const [data, setData] = useState<ProviderUsageSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const read = (refresh = false, alive = () => true) => {
    ensureHarnessSignInChecked(IDS);
    if (!isTauriRuntime()) return;
    void acpProviderUsageDesktop.read(refresh).then(
      (next) => {
        if (!alive()) return;
        setData(next);
        setBusy(false);
        window.dispatchEvent(
          new CustomEvent("sage:usage", { detail: next.quotas }),
        );
      },
      (e: unknown) =>
        alive() &&
        (setErr(e instanceof Error ? e.message : String(e)), setBusy(false)),
    );
  };

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    read(false, () => alive);
    read(true, () => alive);
    if (isTauriRuntime()) {
      void import("@tauri-apps/api/event").then(({ listen }) =>
        listen<ProviderUsageSummary>("provider-usage-changed-v1", (event) => {
          if (!alive || !event.payload) return;
          setData(event.payload);
          setBusy(false);
          window.dispatchEvent(
            new CustomEvent("sage:usage", { detail: event.payload.quotas }),
          );
        }).then(
          (remove) => {
            if (alive) unlisten = remove;
            else remove();
          },
          () => undefined,
        ),
      );
    }
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  return (
    <section className="ur-sec" aria-label="Provider usage">
      {err && <p className="composer__harness-error">{err}</p>}
      <div className="ur-list">
        {visibleIds.map((id) => {
          const idx = IDS.indexOf(id);
          const h = harnesses.find((item) => item.id === id);
          const q = data?.quotas.find(
            (row) => row.harnessId === id || row.harnessId.startsWith(`${id}-`),
          );
          const signIn = harnessSignInStatus(id).state;
          const available = h?.installState === "available";
          const needsSignIn = signIn === "signedOut" || signIn === "refused";
          const planLabel = q?.plan ? `${q.plan} plan` : null;
          const badge = planLabel ?? BADGE[signIn];
          const windows = q?.windows ?? [];
          const emptyText = !available && h
            ? "Not installed"
            : needsSignIn
              ? "Sign in to track usage"
              : busy || !data
                ? "Signed in · Checking usage…"
                : "Signed in · Refresh to check usage";
          const canSignIn = available && needsSignIn;
          return (
            <div key={id} className="ur-provider">
              <div className="ur-hd">
                <div className="ur-top">
                  <span className="ur-ttl">{h?.name ?? NAMES[idx]}</span>
                  {badge ? (
                    <span className="ur-bdg" data-state={signIn}>
                      {badge}
                    </span>
                  ) : null}
                </div>
                <div className="ur-hd-actions">
                  <button
                    type="button"
                    className="ur-ref"
                    aria-label="Refresh provider usage"
                    disabled={busy}
                    onClick={() => (setBusy(true), setErr(null), read(true))}
                  >
                    <RefreshCw size={12} aria-hidden="true" />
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
              {windows.length > 0 ? (
                <ul className="ur-windows">
                  {windows.map((w) => {
                    const pct = Math.max(0, Math.min(100, Math.round(w.usedPercent)));
                    const left = Math.max(0, 100 - pct);
                    return (
                      <li
                        key={`${w.label ?? ""}:${w.windowMinutes}`}
                        className="ur-card"
                      >
                        <div className={`ur-ring ur-ring--sm ${tone(pct)}`}>
                          <svg
                            width={32}
                            height={32}
                            viewBox="0 0 44 44"
                            aria-hidden="true"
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
                            <span className="ur-win-title">{windowTitle(w)}</span>
                            <span className="ur-win-left">{`${left}% left`}</span>
                          </div>
                          {w.resetsAtMs ? (
                            <span className="ur-sub">{resetText(w.resetsAtMs)}</span>
                          ) : null}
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
  props: {
    id?: string;
    triggerRef: RefObject<HTMLElement | null>;
    ariaLabel: string;
    cls: string;
    onDismiss: () => void;
  },
  body: ReactNode,
) {
  return (
    <MenuPopover
      open
      placement="above-start"
      focusStrategy="none"
      id={props.id ?? "rail-pop"}
      triggerRef={props.triggerRef}
      ariaLabel={props.ariaLabel}
      className={`rail-popover ${props.cls}`}
      onDismiss={props.onDismiss}
    >
      {body}
    </MenuPopover>
  );
}

/** Rail footer popover displaying Claude Code or Codex quotas & sign-in state. */
export function ProviderUsagePopover({
  menuId,
  providerId,
  triggerRef,
  onClose,
}: {
  menuId?: string;
  providerId?: UsageProviderId;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  const label =
    providerId === "claude-code"
      ? "Claude Code usage and sign-in"
      : providerId === "codex"
        ? "Codex usage and sign-in"
        : "Provider usage and sign-in";
  return railPopover(
    {
      id: menuId,
      triggerRef,
      ariaLabel: label,
      cls: "rail-usage-popover",
      onDismiss: onClose,
    },
    <ProviderUsageRings providerId={providerId} onClose={onClose} />,
  );
}

/** Rail footer popover displaying the active local host name. */
export function LocalHostPopover({
  menuId,
  hostName,
  triggerRef,
  onClose,
}: {
  menuId?: string;
  hostName: string;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return railPopover(
    {
      id: menuId,
      triggerRef,
      ariaLabel: `${hostName} local host`,
      cls: "rail-host-popover",
      onDismiss: onClose,
    },
    <div className="rail-host-popover__card">
      <Laptop size={16} aria-hidden="true" />
      <div className="rail-host-popover__meta">
        <strong className="rail-host-popover__name">{hostName}</strong>
        <span className="rail-host-popover__sub">
          Local · Sessions run on this machine
        </span>
      </div>
    </div>,
  );
}
