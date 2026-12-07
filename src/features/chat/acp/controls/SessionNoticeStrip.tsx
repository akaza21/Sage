import type { ComponentProps } from "react";
import { lazyParts } from "../../../../ui/lazyPartsFactory";
import type * as ChromeChunk from "./ComposerChrome";
import { useState } from "react";

import {
  SESSION_NOTICES_MAX,
  type AcpChatPage,
  type SessionNotice,
} from "../../../../domain/acp/acpProjection";
import { Notice } from "../../../../ui/Notice";
import "./session-notice-strip.css";
import { ConversationView } from "../../conversation/MessageActionsTrigger";

export {
  ConversationView,
  MessageActionsTrigger,
  PromptActions,
} from "../../conversation/MessageActionsTrigger";
export { ChatHomeSuggestions } from "../../home/ChatHomeSuggestions";
export {
  McpStatusChip,
  UsageLimitBanner,
} from "./SessionNoticeStripUsageBanner";

/** `active` is the strip after the turns, for what is live in the session:
 * its background tasks and the latest turn's Undo. */
export function SessionStrip({
  page,
  hasEarlier,
  active,
}: {
  page: AcpChatPage;
  hasEarlier?: boolean;
  active?: true;
}) {
  const latest = page.turns.at(-1);
  const latestHasPromptUndo = Boolean(
    latest &&
    latest.terminalAt != null &&
    latest.items.some(
      (item) =>
        item.kind === "text" &&
        item.payload.role === "user" &&
        !!item.payload.text.trim(),
    ),
  );
  return active ? (
    <ConversationView
      view="SessionSurfacePanel"
      surface={page.sessionSurface}
      chatId={page.chatId}
      hideUndo={latestHasPromptUndo}
    />
  ) : (
    <>
      {page.forkedFrom && !hasEarlier && (
        <ConversationView
          view="ForkDivider"
          parentChatId={page.forkedFrom}
          forkTurnId={page.forkedFromTurnId}
          forkChatId={page.chatId}
        />
      )}
      {!!page.sessionNotices?.length && (
        <SessionNoticeStrip
          session={`${page.chatId}\0${page.currentSessionId}`}
          notices={page.sessionNotices}
        />
      )}
    </>
  );
}

// Dismissals belong to one `session` and to the notices it still has, so the
// dismissed set never outgrows the list.
export function SessionNoticeStrip({
  session,
  notices: records,
}: {
  session: string;
  notices: readonly SessionNotice[];
}) {
  const notices = records.slice(-SESSION_NOTICES_MAX);
  const [dismissed, setDismissed] = useState<readonly string[]>([]);
  const ver = (n: SessionNotice) =>
    `${session}\0${n.identity}\0${n.level}\0${n.text}`;
  const current = notices.map(ver);
  const kept = dismissed.filter((v) => current.includes(v));
  if (kept.length !== dismissed.length) setDismissed(kept);
  const shown = notices.filter(
    (n, i) =>
      // Usage limits, MCP problems and startup chatter render outside the transcript.
      !n.usageLimit &&
      !/^(?:mcp|plugin)-/.test(n.identity ?? "") &&
      n.source !== "codex mcp" &&
      (!n.diagnostic || n.level === "error") &&
      !kept.includes(current[i]),
  );
  if (!shown.length) return null;
  const dismiss = (recs: readonly SessionNotice[]) =>
    setDismissed([...kept, ...recs.map(ver)]);
  return (
    <section className="acp-session-notices" aria-label="Session notices">
      <ul>
        {shown.map((n) => (
          <li key={n.identity} className="acp-session-notice">
            <Notice
              identity={`${session}\0${n.identity}`}
              severity={n.level === "error" ? "blocking" : n.level}
              message={n.text}
              details={n.source ? `Source: ${n.source}` : undefined}
              // Saved notices replay on every mount; only errors interrupt, as before.
              announce={n.level === "error"}
            />
            <button
              type="button"
              className="acp-session-notice__dismiss"
              aria-label={`Dismiss ${n.level === "info" ? "notice" : n.level}: ${n.text}`}
              onClick={() => dismiss([n])}
            >
              ×
            </button>
          </li>
        ))}
      </ul>
      {shown.length > 1 && (
        <button
          type="button"
          className="notice__text-link acp-session-notices__clear"
          onClick={() => dismiss(shown)}
        >
          Dismiss all
        </button>
      )}
    </section>
  );
}

const ChromePart = lazyParts<typeof ChromeChunk>(
  () => import("./ComposerChrome"),
);

/**
 * Fetches the composer chrome only while the session reports some; the
 * native view carries `chrome` only then.
 */
export function ComposerChromeGate(
  props: ComponentProps<typeof ChromeChunk.ComposerChrome>,
) {
  const surface = props.chatAuth?.page?.sessionSurface;
  return surface && typeof surface === "object" && "chrome" in surface ? (
    <ChromePart part="ComposerChrome" {...props} />
  ) : null;
}
