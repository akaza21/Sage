import { useId, useState, type RefObject } from "react";
import { useStore } from "zustand";
import "../../styles/composer-command-panel.css";
import { acpProjectionStoreFor } from "../../app/acpProjectionRegistry";
import { useChatAccessStore } from "../../app/sessionAccessActions";
import { useSessionAccessModeStore } from "../../app/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage } from "../../domain/acp";
import type { SessionNotice } from "../../domain/acpProjection";
import type { AcpCommandPanel } from "../../domain/acpCommand";
import type { AcpUsageRequest } from "../../domain/acpUsage";
import { MenuPopover } from "../../ui/MenuPopover";
import { currentSession } from "./acp/acpTurnState";
import { currentChatUsage } from "./acp/chatUsage";
import { currentContext } from "./acp/useAcpChatActions";
import { chatAccessCandidates, chatAccessEffective } from "./chatAccessMode";
import { confirmedComposerModel } from "./inheritedComposerModel";
import type * as McpChunk from "./ComposerMcpServers";
import type * as LimitsChunk from "./ComposerUsageLimits";
import { lazyParts } from "./lazyParts";

export { LocalHostPopover, ProviderUsagePopover } from "./ProviderUsageRings";

const Mcp = lazyParts<typeof McpChunk>(() => import("./ComposerMcpServers"));
const Usage = lazyParts<typeof LimitsChunk>(
  () => import("./ComposerUsageLimits"),
);

export function ComposerCommandPanel({
  kind,
  boundChatId,
  fieldRef,
  notices,
  onClose,
}: {
  kind: AcpCommandPanel;
  boundChatId?: string;
  fieldRef: RefObject<HTMLElement | null>;
  notices?: readonly SessionNotice[];
  onClose: () => void;
}) {
  const id = useId();
  const page = useStore(
    acpProjectionStoreFor(boundChatId),
    (state) => state.page,
  );
  // Keep the runtime captured at open; reopening picks a new one.
  const [request] = useState<AcpUsageRequest | null>(() => {
    const session = page ? currentSession(page) : null;
    const context = currentContext(boundChatId);
    return !session?.runtimeEpoch || session.residency !== "hot" || !context
      ? null
      : {
          ...context.scope,
          projectGeneration: context.commandProjectGeneration,
          sessionId: session.id,
          runtimeEpoch: session.runtimeEpoch,
        };
  });
  return (
    <MenuPopover
      id={id}
      role="dialog"
      ariaLabel={
        notices
          ? "MCP server status"
          : kind === "mcp"
            ? "MCP servers"
            : "Session status"
      }
      className="composer__popover composer-command-panel"
      placement="above-start"
      open
      triggerRef={fieldRef}
      onDismiss={onClose}
    >
      {notices?.length ? (
        <ul className="mcp-status-popover__notes">
          {notices.map((n, index) => (
            <li key={n.identity ?? index}>{n.text}</li>
          ))}
        </ul>
      ) : null}
      {kind !== "mcp" ? (
        <SessionStatus page={page} request={request} />
      ) : request || !notices ? (
        <Mcp part="ComposerMcpServers" request={request} />
      ) : (
        <p role="status">
          Start a session to sign in or reconnect MCP servers.
        </p>
      )}
    </MenuPopover>
  );
}

function SessionStatus({
  page,
  request,
}: {
  page: AcpChatPage | null;
  request: AcpUsageRequest | null;
}) {
  const bid = page ? currentSession(page)?.bindingId : undefined;
  const config = page?.sessionConfig;
  const capabilities = useWorkbenchStore(
    (s) => s.harnesses.find((h) => h.bindingId === bid)?.accessModes,
  );
  const stored = useSessionAccessModeStore((s) =>
    bid ? s.modes[bid] : undefined,
  );
  const chat = useChatAccessStore((s) =>
    config ? s.modes[config.sageAgentSessionId] : undefined,
  );
  const candidates = chatAccessCandidates(
    capabilities,
    config?.modes?.availableModes.map((m) => m.id) ?? null,
  );
  const effective = chatAccessEffective(stored, candidates, chat);
  const access = candidates.find(({ id }) => id === effective)?.label ?? null;
  const model = confirmedComposerModel(config);
  const context = currentChatUsage(page);
  const fmt = (n: number) => n.toLocaleString();
  const rows = (
    [
      ["Model", model?.model],
      ["Effort", model?.effort],
      ["Access", access],
      [
        "Context",
        context?.contextWindow
          ? `${fmt(context.totalTokens)} / ${fmt(context.contextWindow)} tokens`
          : null,
      ],
    ] satisfies [string, string | null | undefined][]
  ).filter((r): r is [string, string] => !!r[1]);
  return [
    rows.length ? (
      <dl key="s" className="composer-command-panel__status">
        {rows.map(([term, value]) => (
          <div key={term}>
            <dt>{term}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    ) : (
      <p key="e" role="status">
        Status appears once the session is running.
      </p>
    ),
    request && page?.usage ? (
      <div key="u" className="composer-usage">
        <Usage part="UsageReport" request={request} />
      </div>
    ) : null,
  ];
}

export function McpStatusPopover(p: {
  boundChatId?: string;
  notices: readonly SessionNotice[];
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return (
    <ComposerCommandPanel
      kind="mcp"
      boundChatId={p.boundChatId}
      fieldRef={p.triggerRef}
      notices={p.notices}
      onClose={p.onClose}
    />
  );
}
