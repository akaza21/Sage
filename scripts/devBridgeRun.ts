import { open, stat } from "node:fs/promises";
import type { IncomingMessage, ServerResponse } from "node:http";
import type { Plugin } from "vite";

/** Same-origin path the dev tab reads its bridge run from. */
export const BRIDGE_RUN_PATH = "/__sage/bridge-run";
/** The page that pairs with the live backend before mounting the app. */
export const BRIDGE_PAGE_PATH = "/src/devBridge/bridge.html";
/** The debug app's own window reports here once it has loaded its page. */
export const HOST_READY_PATH = "/__sage/host-ready";
const MAX_RECORD_BYTES = 512;

type BridgeRun = { run: string; bridgePort: number; code?: string };

/**
 * Reads at most MAX_RECORD_BYTES + 1 bytes, so a corrupt or oversized record
 * is refused before it is decoded. Undefined: missing, unreadable or too big.
 */
async function readRecord(file: string): Promise<string | undefined> {
  let handle;
  try {
    handle = await open(file, "r");
    const buffer = Buffer.alloc(MAX_RECORD_BYTES + 1);
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0);
    if (bytesRead > MAX_RECORD_BYTES) return undefined;
    return buffer.toString("utf8", 0, bytesRead);
  } catch {
    return undefined;
  } finally {
    await handle?.close();
  }
}

/** When the record was last written; never, if it cannot be read. */
async function publishedAt(file: string): Promise<number> {
  try {
    return (await stat(file)).mtimeMs;
  } catch {
    return Number.POSITIVE_INFINITY;
  }
}

function parseRun(text: string): BridgeRun | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!value || typeof value !== "object") return undefined;
  const { run, bridgePort, code, pid } = value as Record<string, unknown>;
  if (typeof run !== "string" || !/^[a-f0-9]{32}$/.test(run)) return undefined;
  if (
    typeof bridgePort !== "number" ||
    !Number.isInteger(bridgePort) ||
    bridgePort < 1 ||
    bridgePort > 65535
  )
    return undefined;
  if (
    code !== undefined &&
    (typeof code !== "string" || !/^[a-f0-9]{64}$/.test(code))
  )
    return undefined;
  // A run whose backend has exited (a Rust rebuild) is no run at all.
  if (typeof pid === "number" && Number.isInteger(pid) && !isAlive(pid))
    return undefined;
  return code === undefined ? { run, bridgePort } : { run, bridgePort, code };
}

function isAlive(pid: number) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function reply(response: ServerResponse, status: number, body: string) {
  // No CORS headers: another origin can never read a run, even by mistake.
  response.statusCode = status;
  response.setHeader("Cache-Control", "no-store");
  response.setHeader("Content-Type", "application/json");
  response.end(body);
}

/**
 * Serves the debug bridge's run record (port and single-use pairing code,
 * written by `src-tauri/src/dev_bridge/run_record.rs` into the disposable
 * profile) to same-origin page scripts only. 404: this dev server has no
 * backend; 503: the backend has not published a run yet.
 */
export function bridgeRunHandler(runFile: string | undefined) {
  // Tauri admits a command only from a window showing an app page. Until the
  // debug app's window has loaded src/devBridge/host.html it shows
  // about:blank, so a tab paired earlier has every call refused. The window
  // can load only after the run is published (both happen in app setup, and
  // the window navigates once setup returns), so a pairing code is handed out
  // only after a host page load that is newer than its record.
  let hostReadyAt = 0;
  return async (
    request: IncomingMessage,
    response: ServerResponse,
    next: () => void,
  ) => {
    const [route, query] = (request.url ?? "").split("?", 2);
    // With a live backend the app root is the paired page, so the plain dev
    // URL never lands on the "backend isn't running" screen.
    if (runFile && (route === "/" || route === "/index.html")) {
      const page = query ? `${BRIDGE_PAGE_PATH}?${query}` : BRIDGE_PAGE_PATH;
      // The bridge admits only the 127.0.0.1 origin, so a localhost tab moves there.
      const localhost = /^localhost:(\d{1,5})$/i.exec(
        request.headers.host ?? "",
      );
      response.statusCode = 302;
      response.setHeader(
        "Location",
        localhost ? `http://127.0.0.1:${localhost[1]}${page}` : page,
      );
      response.setHeader("Cache-Control", "no-store");
      response.end();
      return;
    }
    if (route === HOST_READY_PATH) {
      if (
        request.method !== "POST" ||
        request.headers["sec-fetch-site"] !== "same-origin"
      ) {
        reply(response, 403, "{}");
        return;
      }
      hostReadyAt = Date.now();
      reply(response, 200, "{}");
      return;
    }
    if (route !== BRIDGE_RUN_PATH) {
      next();
      return;
    }
    if (request.method !== "GET") {
      reply(response, 405, "{}");
      return;
    }
    if (request.headers["sec-fetch-site"] !== "same-origin") {
      reply(response, 403, "{}");
      return;
    }
    if (!runFile) {
      reply(response, 404, "{}");
      return;
    }
    const text = await readRecord(runFile);
    const run = text === undefined ? undefined : parseRun(text);
    const hostLoaded =
      run?.code === undefined || hostReadyAt >= (await publishedAt(runFile));
    if (run && hostLoaded) reply(response, 200, JSON.stringify(run));
    else reply(response, 503, "{}");
  };
}

/** Dev server only (`apply: "serve"`); builds never carry the route. */
export function devBridgeRunPlugin(
  runFile = process.env.SAGE_DEV_BRIDGE_RUN_FILE,
): Plugin {
  return {
    name: "sage-dev-bridge-run",
    apply: "serve",
    configureServer(server) {
      const handle = bridgeRunHandler(runFile);
      server.middlewares.use((request, response, next) => {
        void handle(request, response, next);
      });
    },
  };
}
