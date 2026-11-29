// Named under SessionNoticeStrip so the bundler keeps it in that lazy chunk,
// not the Agent workbench chunk (see vite.config.ts).
import { useState } from "react";

import type { AcpChatPage } from "../../../domain/acpProjection";
import { CircleAlert, TriangleAlert } from "../../../ui/leanIcons";
import { CommandPanelPart } from "../lazyParts";
import "./usage-limit-banner.css";

const okN = (v: unknown, max = 1e12) =>
  Number.isSafeInteger(v) && (v as number) >= 0 && (v as number) <= max
    ? (v as number)
    : null;
const okS = (v: unknown) =>
  typeof v === "string" && v && v.length <= 128 ? v : null;

const isPassiveMcpNeedsAuth = (text: string) =>
  /needs sign-in before its tools can be used/i.test(text);

/** Usage-limit warnings (>=80% or reached) + compact MCP status pill above composer. */
export function UsageLimitBanner({ page }: { page: AcpChatPage }) {
  const session = `${page.chatId}\0${page.currentSessionId}`;
  const [now] = useState(Date.now);
  const [mcpBtn, setMcpBtn] = useState<HTMLButtonElement | null>(null);
  const [hidden, setHidden] = useState<string[]>([]);
  const [dismissedMcp, setDismissedMcp] = useState<string | null>(null);
  const all = page.sessionNotices ?? [];
  const mcp =
    dismissedMcp === session
      ? []
      : all.filter(
          (n) =>
            (n.identity?.startsWith("mcp-") || n.source === "codex mcp") &&
            (n.level === "error" || !isPassiveMcpNeedsAuth(n.text)),
        );
  const today = new Date(now).toDateString();
  const rows = all.flatMap((n) => {
    const key = `${session}\0${n.identity}\0${n.level}`;
    const v = n.usageLimit as Record<string, unknown> | undefined;
    const provider = v && typeof v === "object" ? okS(v.provider) : null;
    if (!provider || n.level === "info" || hidden.includes(key)) return [];
    const resets = okN(v!.resetsAt);
    const at = resets !== null ? new Date(resets * 1_000) : null;
    if (at && +at <= now) return [];
    const pct = okN(v!.usedPercent, 100);
    const err = n.level === "error";
    if (!err && pct !== null && pct < 80) return [];
    const mins = okN(v!.windowMinutes);
    const lbl = okS(v!.label);
    const span = !mins
      ? ""
      : mins === 10_080
        ? "weekly "
        : mins % 1_440
          ? mins % 60
            ? `${mins}-minute `
            : `${mins / 60}-hour `
          : `${mins / 1_440}-day `;
    const name = `${span}${provider}${lbl ? ` ${lbl}` : ""} limit`;
    const lead = err
      ? `You've reached your ${name}`
      : pct !== null
        ? `${pct}% of your ${name} used`
        : `You're close to your ${name}`;
    const text = at
      ? `${lead} · resets ${at.toLocaleString(undefined, {
          weekday: at.toDateString() === today ? undefined : "short",
          hour: "numeric",
          minute: "2-digit",
        })}`
      : lead;
    const Icon = err ? CircleAlert : TriangleAlert;
    return (
      <li
        key={n.identity}
        className={`usage-limit-banner usage-limit-banner--${n.level}`}
        role={err ? "alert" : "status"}
      >
        <Icon size={14} />
        <span className="usage-limit-banner__text">{text}</span>
        <button
          type="button"
          className="usage-limit-banner__dismiss"
          aria-label={`Dismiss: ${text}`}
          onClick={() => setHidden([...hidden, key])}
        >
          ×
        </button>
      </li>
    );
  });
  if (!rows.length && !mcp.length) return null;
  return (
    <>
      {rows.length > 0 && (
        <ul className="usage-limit-banners" aria-label="Usage limits">
          {rows}
        </ul>
      )}
      {mcp.length > 0 && (
        <div className="mcp-status-row">
          <button
            type="button"
            className="mcp-status-pill"
            data-level={
              mcp.some((n) => n.level === "error") ? "error" : undefined
            }
            aria-haspopup="dialog"
            aria-expanded={!!mcpBtn}
            aria-label={`MCP server issues (${mcp.length})`}
            onClick={(e) => setMcpBtn(mcpBtn ? null : e.currentTarget)}
          >
            MCP · {mcp.length}
          </button>
          <button
            type="button"
            className="mcp-status-dismiss"
            aria-label="Dismiss MCP issues for this session"
            onClick={() => {
              setMcpBtn(null);
              setDismissedMcp(session);
            }}
          >
            ×
          </button>
          {mcpBtn && (
            <CommandPanelPart
              part="McpStatusPopover"
              boundChatId={page.chatId}
              notices={mcp}
              triggerRef={{ current: mcpBtn }}
              onClose={() => setMcpBtn(null)}
            />
          )}
        </div>
      )}
    </>
  );
}
