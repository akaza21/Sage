import { act, cleanup, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { mountTerminalExtras } from "./TerminalContextMenu";

describe("TerminalContextMenu", () => {
  afterEach(() => {
    // Unmount before this nested teardown; the global cleanup runs after it.
    cleanup();
    vi.unstubAllGlobals();
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown })
      .__TAURI_INTERNALS__;
  });

  it("pastes via navigator.clipboard on Ctrl+V on Windows", async () => {
    let handler: ((e: KeyboardEvent) => boolean) | undefined;
    const term = {
      paste: vi.fn(),
      focus: vi.fn(),
      attachCustomKeyEventHandler: (h: (e: KeyboardEvent) => boolean) => {
        handler = h;
      },
    };
    vi.stubGlobal("navigator", {
      ...navigator,
      platform: "Win32",
      clipboard: {
        readText: () => Promise.resolve("echo pasted"),
        writeText: vi.fn(),
      },
    });
    const el = document.createElement("div");
    document.body.append(el);
    const cleanupMount = mountTerminalExtras(el, term, "s1", () => true);
    const passed = handler!(
      new KeyboardEvent("keydown", { key: "v", ctrlKey: true }),
    );
    await act(async () => {});
    expect(passed).toBe(false);
    expect(term.paste).toHaveBeenCalledWith("echo pasted");
    cleanupMount();
    el.remove();
  });

  it("falls back to native Rust clipboard read when WebView2 denies navigator.clipboard", async () => {
    const invoke = vi.fn(async (cmd: string) =>
      cmd === "read_terminal_clipboard_text" ? "native fallback" : "",
    );
    (
      window as unknown as { __TAURI_INTERNALS__?: { invoke: typeof invoke } }
    ).__TAURI_INTERNALS__ = { invoke };
    let handler: ((e: KeyboardEvent) => boolean) | undefined;
    const term = {
      paste: vi.fn(),
      focus: vi.fn(),
      attachCustomKeyEventHandler: (h: (e: KeyboardEvent) => boolean) => {
        handler = h;
      },
    };
    vi.stubGlobal("navigator", {
      ...navigator,
      platform: "Win32",
      clipboard: {
        readText: () =>
          Promise.reject(new DOMException("Denied", "NotAllowedError")),
        writeText: vi.fn(),
      },
    });
    const el = document.createElement("div");
    document.body.append(el);
    const cleanupMount = mountTerminalExtras(el, term, "s2", () => true);
    handler!(new KeyboardEvent("keydown", { key: "v", ctrlKey: true }));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "read_terminal_clipboard_text",
        {},
        undefined,
      );
      expect(term.paste).toHaveBeenCalledWith("native fallback");
    });
    cleanupMount();
    el.remove();
  });

  it("opens Sage's terminal menu on right-click and suppresses browser contextmenu", async () => {
    const el = document.createElement("div");
    el.className = "terminal-dock__screen";
    const term = {
      paste: vi.fn(),
      focus: vi.fn(),
      hasSelection: () => false,
    };
    document.body.append(el);
    const cleanupMount = mountTerminalExtras(el, term, "s3", () => true);
    const event = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      clientX: 10,
      clientY: 10,
    });
    await act(async () => {
      el.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(
      await screen.findByRole("menu", { name: "Terminal actions" }),
    ).toBeInTheDocument();
    cleanupMount();
    el.remove();
  });
});
