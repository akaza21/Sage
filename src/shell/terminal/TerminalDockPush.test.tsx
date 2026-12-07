import { render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const nativeEvents = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeEventMock(),
);
const ipc = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: nativeEvents.listen,
  pushHandler: null as ((event: { payload: unknown }) => void) | null,
  unlisten: vi.fn(),
  written: [] as string[],
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    _core = {
      _renderService: {
        dimensions: { device: { cell: { width: 8, height: 16 } } },
      },
    };
    options: Record<string, unknown> = {};
    open(parent: HTMLElement) {
      const s = document.createElement("div");
      s.className = "xterm-screen";
      parent.append(s);
    }
    resize(cols: number, rows: number) {
      this.cols = cols;
      this.rows = rows;
    }
    write(data: Uint8Array | string, done?: () => void) {
      const text =
        typeof data === "string" ? data : new TextDecoder().decode(data);
      ipc.written.push(text);
      done?.();
    }
    focus() {}
    refresh() {}
    dispose() {}
    onData() {
      return { dispose() {} };
    }
  },
}));

import TerminalDock from "./TerminalDock";

const scope = {
  projectId: "project-1",
  projectGeneration: "2",
  chatId: "chat-1",
};
const session = {
  sessionId: "f99cd56a-32d9-4600-a1f6-269e05734268",
  revision: "1",
  shellPath: "C:\\Windows\\System32\\cmd.exe",
};

beforeEach(() => {
  ipc.invoke.mockReset();
  ipc.listen.mockReset();
  ipc.unlisten.mockReset();
  ipc.pushHandler = null;
  ipc.written = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
});

it("streams contiguous coalesced PTY pushes without polling and resyncs via non-blocking read on gap", async () => {
  ipc.listen.mockImplementation(
    async (_name: string, handler: (event: { payload: unknown }) => void) => {
      ipc.pushHandler = handler;
      return ipc.unlisten;
    },
  );
  // Initial non-blocking catchup returns empty; later gap catchup fills [3..6).
  ipc.invoke
    .mockResolvedValueOnce({
      bytesBase64: "",
      nextCursor: "0",
      truncations: "0",
      truncated: false,
    })
    .mockResolvedValueOnce({
      bytesBase64: btoa("DEF"),
      nextCursor: "6",
      truncations: "0",
      truncated: false,
    })
    .mockResolvedValueOnce({
      bytesBase64: "",
      nextCursor: "6",
      truncations: "0",
      truncated: false,
    });

  render(
    <TerminalDock
      visible
      scope={scope}
      session={session}
      ended={false}
      onStatus={() => undefined}
    />,
  );

  await waitFor(() => expect(ipc.pushHandler).not.toBeNull());
  await waitFor(() => expect(ipc.invoke).toHaveBeenCalledTimes(1));
  expect(ipc.invoke).toHaveBeenCalledWith("terminal_read", {
    request: {
      scope,
      handle: { sessionId: session.sessionId, revision: session.revision },
      cursor: "0",
      wait: false,
    },
  });

  // Contiguous push [0..3) renders immediately without any terminal_read IPC.
  ipc.pushHandler?.({
    payload: {
      sessionId: session.sessionId,
      revision: session.revision,
      cursor: "0",
      nextCursor: "3",
      bytesBase64: btoa("ABC"),
      truncated: false,
    },
  });
  await waitFor(() => expect(ipc.written.join("")).toBe("ABC"));
  expect(ipc.invoke).toHaveBeenCalledTimes(1);

  // Out-of-order push [4..6) triggers non-blocking catchup from cursor "3".
  ipc.pushHandler?.({
    payload: {
      sessionId: session.sessionId,
      revision: session.revision,
      cursor: "4",
      nextCursor: "6",
      bytesBase64: btoa("EF"),
      truncated: false,
    },
  });
  await waitFor(() => expect(ipc.written.join("")).toBe("ABCDEF"));
});

it("falls back automatically to long-poll reads when push subscription fails", async () => {
  ipc.listen.mockRejectedValue(new Error("events unavailable"));
  ipc.invoke
    .mockResolvedValueOnce({
      bytesBase64: btoa("fallback-line"),
      nextCursor: "13",
      truncations: "0",
      truncated: false,
    })
    .mockImplementation(() => new Promise(() => undefined));

  render(
    <TerminalDock
      visible
      scope={scope}
      session={session}
      ended={false}
      onStatus={() => undefined}
    />,
  );

  await waitFor(() => expect(ipc.written.join("")).toBe("fallback-line"));
  expect(ipc.invoke).toHaveBeenCalledWith("terminal_read", {
    request: {
      scope,
      handle: { sessionId: session.sessionId, revision: session.revision },
      cursor: "0",
    },
  });
});
