import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  type McpActions,
  mcpAuths,
  mcpConnections,
  type McpInventory,
  type McpServer,
  type McpServerRequest,
} from "../domain/acpMcp";
import type { AcpUsageRequest } from "../domain/acpUsage";
import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { isOneOf, isRecord, safeText } from "./acpDesktopGuards";

const MAX_SERVERS = 64;
const MAX_COUNT = 0xffff_ffff;

const text = (value: unknown, max: number): value is string =>
  typeof value === "string" &&
  value.length > 0 &&
  !/\p{Cc}/u.test(value) &&
  safeText(value, max) !== null;

const nullableText = (value: unknown, max: number) =>
  value === null || text(value, max);

const count = (value: unknown): value is number =>
  Number.isSafeInteger(value) &&
  (value as number) >= 0 &&
  (value as number) <= MAX_COUNT;

function decodeServer(value: unknown): McpServer | null {
  if (
    !isRecord(value) ||
    !text(value.name, 128) ||
    !nullableText(value.title, 256) ||
    !nullableText(value.version, 128) ||
    !isOneOf(value.connection, mcpConnections) ||
    !isOneOf(value.auth, mcpAuths) ||
    !count(value.tools) ||
    !count(value.resources) ||
    !nullableText(value.error, 512) ||
    !(
      value.origin === null ||
      (text(value.origin, 256) && /^https?:\/\//u.test(value.origin))
    )
  )
    return null;
  return {
    name: value.name,
    title: value.title as string | null,
    version: value.version as string | null,
    connection: value.connection,
    auth: value.auth,
    tools: value.tools,
    resources: value.resources,
    error: value.error as string | null,
    origin: value.origin as string | null,
  };
}

function decodeActions(value: unknown): McpActions | null {
  if (
    !isRecord(value) ||
    typeof value.reload !== "boolean" ||
    typeof value.signIn !== "boolean" ||
    typeof value.reconnect !== "boolean"
  )
    return null;
  return {
    reload: value.reload,
    signIn: value.signIn,
    reconnect: value.reconnect,
  };
}

export function decodeMcpInventory(value: unknown): McpInventory | null {
  const actions = isRecord(value) ? decodeActions(value.actions) : null;
  if (
    !isRecord(value) ||
    !actions ||
    typeof value.truncated !== "boolean" ||
    !Array.isArray(value.servers) ||
    value.servers.length > MAX_SERVERS
  )
    return null;
  const servers: McpServer[] = [];
  for (const candidate of value.servers) {
    const server = decodeServer(candidate);
    if (!server) return null;
    servers.push(server);
  }
  return {
    servers,
    truncated: value.truncated,
    actions,
  };
}

function inventory(value: unknown): McpInventory {
  const decoded = decodeMcpInventory(value);
  if (!decoded)
    throw new AcpDesktopError({
      kind: "internal",
      message: "The MCP server list was not a valid bounded response.",
    });
  return decoded;
}

/** `/mcp`: loaded only with its panel. */
export const acpMcpDesktop = {
  async read(request: AcpUsageRequest): Promise<McpInventory> {
    return inventory(await invokeAcp("read_acp_mcp_servers", request));
  },
  async reload(request: AcpUsageRequest): Promise<McpInventory> {
    return inventory(await invokeAcp("reload_acp_mcp_servers", request));
  },
  async reconnect(request: McpServerRequest): Promise<McpInventory> {
    return inventory(await invokeAcp("reconnect_acp_mcp_server", request));
  },
  async signIn(request: McpServerRequest): Promise<void> {
    await invokeAcp("sign_in_acp_mcp_server", request);
  },
  subscribeChanges(
    onChange: (event: AcpMcpChangedV1) => void,
  ): Promise<UnlistenFn> {
    return subscribeMcpChanges(onChange);
  },
};

/** Native says one live session completed a background MCP refresh. */
export interface AcpMcpChangedV1 {
  sageProjectId: string;
  sageChatId: string;
  sageAgentSessionId: string;
  runtimeEpoch: string;
  revision: number;
}

function isNoticeId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= 256;
}

export function decodeMcpNotice(value: unknown): AcpMcpChangedV1 | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return null;
  }
  const notice = value as Record<string, unknown>;
  if (notice.schemaVersion !== 1 || Object.keys(notice).length !== 6) {
    return null;
  }
  if (
    !isNoticeId(notice.sageProjectId) ||
    !isNoticeId(notice.sageChatId) ||
    !isNoticeId(notice.sageAgentSessionId) ||
    !isNoticeId(notice.runtimeEpoch) ||
    typeof notice.revision !== "number" ||
    !Number.isSafeInteger(notice.revision) ||
    notice.revision <= 0
  ) {
    return null;
  }
  return {
    sageProjectId: notice.sageProjectId,
    sageChatId: notice.sageChatId,
    sageAgentSessionId: notice.sageAgentSessionId,
    runtimeEpoch: notice.runtimeEpoch,
    revision: notice.revision,
  };
}

export async function subscribeMcpChanges(
  onChange: (event: AcpMcpChangedV1) => void,
): Promise<UnlistenFn> {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return () => undefined;
  }
  const { listen } = await import("@tauri-apps/api/event");
  return listen("acp-mcp-changed-v1", (event) => {
    const notice = decodeMcpNotice(event.payload);
    if (notice) onChange(notice);
  });
}
