import { useId, useState, type RefObject } from "react";
import { useStore } from "zustand";
import "../../../styles/composer-command-panel.css";
import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import { useChatAccessStore } from "../../../app/chat/sessionAccessActions";
import { useSessionAccessModeStore } from "../../../app/chat/sessionAccessModeStore";
import { useHarnessSlice } from "../../harness";
import type { AcpChatPage } from "../../../domain/acp";
import type { SessionNotice } from "../../../domain/acp/acpProjection";
import type { AcpCommandPanel } from "../../../domain/acp/acpCommand";
import type { AcpUsageRequest } from "../../../domain/acp/acpUsage";
import { MenuPopover } from "../../../ui/MenuPopover";
import { currentSession } from "../acp/turns/acpTurnState";
import { currentChatUsage } from "../acp/projection/chatUsage";
import { currentContext } from "../acp/projection/acpActionContext";
import {
  chatAccessCandidates,
  chatAccessEffective,
} from "../harness-controls/chatAccessMode";
import { confirmedComposerModel } from "../harness-controls/inheritedComposerModel";
import type * as McpChunk from "./ComposerMcpServers";
import type * as LimitsChunk from "../composer/ComposerUsageLimits";
import { lazyParts } from "../../../ui/lazyPartsFactory";

export {
  LocalHostPopover,
  ProviderUsagePopover,
} from "../composer/ProviderUsageRings";

const Mcp = lazyParts<typeof McpChunk>(() => import("./ComposerMcpServers"));
const Usage = lazyParts<typeof LimitsChunk>(
  () => import("../composer/ComposerUsageLimits"),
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
  const isMcp = kind === "mcp";
  // Keep the runtime captured at open; reopening picks a new one.
  const [request] = useState<AcpUsageRequest | null>(() => {
    const session = page && currentSession(page);
    const context = currentContext(boundChatId);
    return session?.runtimeEpoch && session.residency === "hot" && context
      ? {
          ...context.scope,
          projectGeneration: context.commandProjectGeneration,
          sessionId: session.id,
          runtimeEpoch: session.runtimeEpoch,
        }
      : null;
  });
  return (
    <MenuPopover
      id={id}
      role="dialog"
      ariaLabel={
        notices ? "MCP server status" : isMcp ? "MCP servers" : "Session status"
      }
      className="composer__popover composer-command-panel"
      placement="above-start"
      open
      sharedTrigger={!notices}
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
      {!isMcp ? (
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
  const capabilities = useHarnessSlice(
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
  const access = candidates.find(({ id }) => id === effective)?.label;
  const model = confirmedComposerModel(config);
  const context = currentChatUsage(page);
  const rows = [
    ["Model", model?.model],
    ["Effort", model?.effort],
    ["Access", access],
    [
      "Context",
      context?.contextWindow &&
        `${context.totalTokens.toLocaleString()} / ${context.contextWindow.toLocaleString()} tokens`,
    ],
  ].filter((r): r is [string, string] => !!r[1]);
  return (
    <>
      {rows.length ? (
        <dl className="composer-command-panel__status">
          {rows.map(([term, value]) => (
            <div key={term}>
              <dt>{term}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <p role="status">Status appears once the session is running.</p>
      )}
      {request && page?.usage ? (
        <div className="composer-usage">
          <Usage part="UsageReport" request={request} />
        </div>
      ) : null}
    </>
  );
}

export function McpStatusPopover({
  triggerRef,
  ...props
}: {
  boundChatId?: string;
  notices: readonly SessionNotice[];
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return <ComposerCommandPanel kind="mcp" fieldRef={triggerRef} {...props} />;
}
