import {
  type McpActions,
  mcpAuths,
  mcpConnections,
  type McpInventory,
  type McpServer,
  type McpServerRequest,
} from "../domain/acp/acpMcp";
import type { AcpUsageRequest } from "../domain/acp/acpUsage";
import { listenNative } from "../ports/desktopRuntime";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { isOneOf, isRecord, safeText } from "./acpDesktopGuards";
import type { NativeUnlisten } from "../ports/nativeEvents";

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
  ): Promise<NativeUnlisten> {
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
  if (
    !isRecord(value) ||
    value.schemaVersion !== 1 ||
    Object.keys(value).length !== 6 ||
    !isNoticeId(value.sageProjectId) ||
    !isNoticeId(value.sageChatId) ||
    !isNoticeId(value.sageAgentSessionId) ||
    !isNoticeId(value.runtimeEpoch) ||
    typeof value.revision !== "number" ||
    !Number.isSafeInteger(value.revision) ||
    value.revision <= 0
  ) {
    return null;
  }
  return {
    sageProjectId: value.sageProjectId,
    sageChatId: value.sageChatId,
    sageAgentSessionId: value.sageAgentSessionId,
    runtimeEpoch: value.runtimeEpoch,
    revision: value.revision,
  };
}

async function subscribeMcpChanges(
  onChange: (event: AcpMcpChangedV1) => void,
): Promise<NativeUnlisten> {
  if (!isTauriRuntime()) {
    return () => undefined;
  }
  return listenNative<unknown>("acp-mcp-changed-v1", (event) => {
    const notice = decodeMcpNotice(event.payload);
    if (notice) onChange(notice);
  });
}
