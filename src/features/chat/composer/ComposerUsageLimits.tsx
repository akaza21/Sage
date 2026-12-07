import { useEffect, useId, useState, type RefObject } from "react";
import type {
  AcpUsageRequest,
  AcpUsageState,
  SessionSpend,
  UsageWindow,
} from "../../../domain/acp/acpUsage";
import { errorMessage } from "../../../domain/errors";
import { acpUsageDesktop } from "../../../services/acpUsageDesktop";
import { MenuPopover } from "../../../ui/MenuPopover";
import "./composer-usage-limits.css";

const NOTICE: Record<Exclude<AcpUsageState["kind"], "usage">, string> = {
  unsupported: "This account does not report usage.",
  offline: "Usage is available while this chat's session is running.",
  unavailable: "The harness has not reported usage yet.",
};

function windowTitle({ label, windowMinutes: m }: UsageWindow): string {
  if (!m) return label ?? "Usage limit";
  const s =
    m === 10_080
      ? "weekly"
      : !(m % 1_440)
        ? `${m / 1_440}-day`
        : !(m % 60)
          ? `${m / 60}-hour`
          : `${m}-minute`;
  return `${label ? `${label} ${s}` : s[0].toUpperCase() + s.slice(1)} limit`;
}

function UsageLimit({ window: w }: { window: UsageWindow }) {
  const pct = Math.max(0, Math.min(100, w.usedPercent));
  const left = 100 - pct;
  const at = w.resetsAt == null ? null : new Date(w.resetsAt * 1_000);
  return (
    <li className="composer-usage__window">
      <span className="composer-usage__row">
        <svg
          width={24}
          height={24}
          viewBox="0 0 40 40"
          fill="none"
          strokeWidth={5}
          aria-hidden="true"
        >
          <circle cx={20} cy={20} r={15.9} stroke="var(--color-hairline)" />
          <circle
            cx={20}
            cy={20}
            r={15.9}
            stroke={`var(--color-${pct >= 85 ? "danger" : pct >= 60 ? "warning" : "success"})`}
            strokeDasharray={`${pct} ${left}`}
            strokeDashoffset={25}
          />
        </svg>
        <span>{windowTitle(w)}</span>
        <span>{`${left}% left`}</span>
      </span>
      {at && (
        <span className="composer-usage__reset">
          {`Resets ${at.toLocaleString(undefined, {
            weekday:
              at.toDateString() === new Date().toDateString()
                ? undefined
                : "short",
            hour: "numeric",
            minute: "2-digit",
          })}`}
        </span>
      )}
    </li>
  );
}

const compactTokens = new Intl.NumberFormat(undefined, {
  notation: "compact",
  maximumFractionDigits: 1,
});

function SessionSpendRows({
  spend: s,
  labelledBy,
}: {
  spend: SessionSpend;
  labelledBy: string;
}) {
  const rows: [string, string | number | null][] = [
    ["Input", s.inputTokens],
    ["Output", s.outputTokens],
    ["Cache read", s.cacheReadTokens || null],
    ["Cache write", s.cacheWriteTokens || null],
    ["Total tokens", s.totalTokens],
    [
      "Cost",
      s.costUsd == null
        ? null
        : s.costUsd.toLocaleString(undefined, {
            style: "currency",
            currency: "USD",
            minimumFractionDigits: 2,
            maximumFractionDigits: s.costUsd < 1 ? 4 : 2,
          }),
    ],
  ];
  return (
    <dl className="composer-usage__session" aria-labelledby={labelledBy}>
      {rows.map(
        ([k, v]) =>
          v != null && (
            <div key={k} className="composer-usage__row">
              <dt>{k}</dt>
              <dd>{typeof v === "number" ? v.toLocaleString() : v}</dd>
            </div>
          ),
      )}
    </dl>
  );
}

export default function ComposerUsageLimits({
  id,
  context,
  request,
  triggerRef,
  onDismiss,
}: {
  id: string;
  context: { used: number; capacity: number } | null;
  request: AcpUsageRequest;
  triggerRef: RefObject<HTMLElement | null>;
  onDismiss: () => void;
}) {
  return (
    <MenuPopover
      id={id}
      ariaLabel="Usage"
      role="dialog"
      focusStrategy="none"
      placement="above-end"
      open
      triggerRef={triggerRef}
      onDismiss={onDismiss}
      className="composer__popover composer-usage"
    >
      {context && (
        <>
          <div className="composer-usage__heading">
            <span>Context window</span>
            <span>
              {`${Math.max(
                0,
                Math.round((1 - context.used / context.capacity) * 100),
              )}% left`}
            </span>
          </div>
          <p>
            {`${compactTokens.format(context.used)} / ${compactTokens.format(context.capacity)} tokens used`}
          </p>
        </>
      )}
      <UsageReport request={request} includeLimits={false} />
    </MenuPopover>
  );
}

export function UsageReport({
  request,
  includeLimits = true,
}: {
  request: AcpUsageRequest;
  includeLimits?: boolean;
}) {
  const [state, setState] = useState<AcpUsageState | string>();
  const id = useId();
  useEffect(() => {
    let alive = true;
    acpUsageDesktop.read(request).then(
      (n) => alive && setState(n),
      (e: unknown) => alive && setState(errorMessage(e)),
    );
    return () => {
      alive = false;
    };
  }, [request]);
  const snap =
    typeof state === "object" && state?.kind === "usage"
      ? state.snapshot
      : null;
  const visibleWindows = includeLimits && snap ? snap.windows : [];
  const sessionOnly =
    !includeLimits || !!(snap && !visibleWindows.length && snap.session);
  const sid = sessionOnly ? id : `${id}s`;
  if (!includeLimits && snap && !snap.session) return null;
  return (
    <>
      <div className="composer-usage__heading">
        <span id={id}>{sessionOnly ? "This session" : "Usage limits"}</span>
        {includeLimits && snap?.plan && <span>{`${snap.plan} plan`}</span>}
      </div>
      {state == null ? (
        <p role="status">Checking usage…</p>
      ) : typeof state === "string" ? (
        <p role="alert">{state}</p>
      ) : state.kind !== "usage" ? (
        includeLimits ? (
          <p role="status">{NOTICE[state.kind]}</p>
        ) : null
      ) : (
        <>
          {includeLimits && snap!.limitReached && (
            <p role="alert" className="composer-usage__reached">
              Usage limit reached.
            </p>
          )}
          {!!visibleWindows.length && (
            <ul className="composer-usage__windows">
              {visibleWindows.map((w) => (
                <UsageLimit key={`${w.label}:${w.windowMinutes}`} window={w} />
              ))}
            </ul>
          )}
          {snap!.session && (
            <>
              {!sessionOnly && (
                <strong id={sid} className="composer-usage__section">
                  This session
                </strong>
              )}
              <SessionSpendRows spend={snap!.session} labelledBy={sid} />
            </>
          )}
        </>
      )}
    </>
  );
}
