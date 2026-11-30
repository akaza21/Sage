import { useEffect, useEffectEvent, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

import { useEditorSettingsStore } from "../app/editorSettingsStore";
import {
  readUserTerminal,
  resizeUserTerminal,
  TERMINAL_INPUT_BYTES,
  TERMINAL_MAX_COLUMNS,
  TERMINAL_MAX_ROWS,
  terminalErrorCode,
  terminalErrorLabel,
  writeUserTerminal,
  type UserTerminalPage,
  type UserTerminalScope,
  type UserTerminalSession,
} from "../services/userTerminalDesktop";
import { utf8ByteLength } from "../domain/text";
import { withStyleNonce } from "../ports/styleNonce";

/** How long input refused as busy keeps being offered before it is dropped. */
const INPUT_RETRY_MS = 10_000;
const INPUT_RETRY_FIRST_DELAY_MS = 50;
const INPUT_RETRY_MAX_DELAY_MS = 500;
const READ_RETRY_DELAY_MS = 100;
const SCROLLBACK_LINES = 1_000;
/** The only system setting that redefines the theme tokens. */
const FORCED_COLORS_QUERY = "(forced-colors: active)";
// xterm requires two columns for wide characters and at least one row.
const MIN_COLUMNS = 2;
const MIN_ROWS = 1;

type Dimensions = readonly [columns: number, rows: number];

/** xterm 6 has no public cell metrics API. Keep this private seam local. */
type MeasuredTerminal = Terminal & {
  _core: {
    _renderService: {
      dimensions: { device: { cell: { width: number; height: number } } };
    };
  };
};

export type TerminalDockProps = {
  scope: UserTerminalScope;
  session: UserTerminalSession;
  ended: boolean;
  visible: boolean;
  onStatus: (status: string, ended?: boolean) => void;
};

export default function TerminalDock({
  scope,
  session,
  ended,
  onStatus,
  visible,
}: TerminalDockProps) {
  const screenRef = useRef<HTMLDivElement>(null);
  const reportStatus = useEffectEvent(onStatus);
  const displayRef = useRef<((visible: boolean) => void) | null>(null);

  useEffect(() => {
    const element = screenRef.current;
    if (!element) return;
    let stopped = false;
    let showing = false;
    let sessionEnded = ended;
    let pendingInput = "";
    let pendingInputBytes = 0;
    let inputSending = false;
    let resizeActive = false;
    let latestResize: Dimensions | null = null;
    let observedPixelRatio = devicePixelRatio;
    let resumeRead: (() => void) | null = null;
    let fitRequired = true;
    const terminal = new Terminal({
      scrollback: SCROLLBACK_LINES,
      lineHeight: 1.3,
    });
    const options = terminal.options;
    const applyTheme = () => {
      const tokens = getComputedStyle(document.documentElement);
      const token = (name: string) =>
        tokens.getPropertyValue(name).trim() || undefined;
      const text = token("--color-text-primary");
      const font = token("--font-family-mono");
      if (font) options.fontFamily = font;
      options.fontSize =
        useEditorSettingsStore.getState().settings["terminal.fontSize"];
      options.theme = {
        background: token("--color-canvas"),
        foreground: text,
        cursor: text,
        selectionBackground: token("--color-selection"),
      };
    };
    // xterm has no nonce option; its renderer and viewport create their
    // <style> elements inside open().
    withStyleNonce(element.ownerDocument, () => terminal.open(element));

    async function pollOutput(): Promise<void> {
      let cursor = "0";
      // One bounded page may settle while hidden; render it before reading again.
      let page: UserTerminalPage | undefined;
      try {
        while (!stopped) {
          // A pending native read owns an exclusive lease and cannot be
          // replaced on hide.
          if (!showing) {
            await new Promise<void>((resolve) => {
              resumeRead = resolve;
            });
            continue;
          }
          if (!page) {
            try {
              page = await readUserTerminal(scope, session, cursor);
            } catch (error) {
              if (terminalErrorCode(error) === "busy") {
                await new Promise((resolve) =>
                  setTimeout(resolve, READ_RETRY_DELAY_MS),
                );
                continue;
              }
              throw error;
            }
          }
          if (stopped || !showing) continue;
          const output = page;
          page = undefined;
          if (output.truncated) terminal.write("\r\n[Truncated]\r\n");
          await new Promise<void>((resolve) =>
            terminal.write(output.bytes, resolve),
          );
          cursor = output.nextCursor;
        }
      } catch (error) {
        if (!stopped) reportStatus(terminalErrorLabel(error));
      }
    }

    async function drainResizes(): Promise<void> {
      resizeActive = true;
      try {
        while (latestResize && !stopped) {
          const next = latestResize;
          latestResize = null;
          try {
            await resizeUserTerminal(scope, session, ...next);
          } catch (error) {
            if (!latestResize && !stopped)
              reportStatus(terminalErrorLabel(error));
          }
        }
      } finally {
        resizeActive = false;
      }
    }

    async function drainInput(): Promise<void> {
      inputSending = true;
      try {
        while (pendingInput && !stopped && !sessionEnded) {
          const chunk = pendingInput;
          pendingInput = "";
          pendingInputBytes = 0;
          try {
            const started = Date.now();
            for (
              let delay = INPUT_RETRY_FIRST_DELAY_MS;
              !stopped;
              delay = Math.min(delay * 2, INPUT_RETRY_MAX_DELAY_MS)
            ) {
              try {
                await writeUserTerminal(scope, session, chunk);
                break;
              } catch (error) {
                if (
                  terminalErrorCode(error) !== "busy" ||
                  stopped ||
                  Date.now() - started >= INPUT_RETRY_MS
                )
                  throw error;
              }
              await new Promise((resolve) => setTimeout(resolve, delay));
            }
          } catch (error) {
            pendingInput = "";
            pendingInputBytes = 0;
            sessionEnded = terminalErrorCode(error) === "ended";
            if (!stopped) reportStatus(terminalErrorLabel(error), sessionEnded);
            break;
          }
        }
      } finally {
        inputSending = false;
      }
    }

    // The terminal owns its event emitters and disposes their listeners with it.
    terminal.onData((data) => {
      if (stopped || sessionEnded || !showing || !data) return;
      const byteLength = utf8ByteLength(data);
      if (pendingInputBytes + byteLength > TERMINAL_INPUT_BYTES) {
        reportStatus(
          "Input was not sent: terminal input buffer limit reached.",
        );
        return;
      }
      pendingInput += data;
      pendingInputBytes += byteLength;
      if (!inputSending) void drainInput();
    });
    const refreshDimensions = () => {
      if (stopped || !showing || !element.clientWidth || !element.clientHeight)
        return;
      const dpr = devicePixelRatio;
      if (dpr !== observedPixelRatio) {
        observedPixelRatio = dpr;
        terminal.refresh(0, terminal.rows - 1);
      }
      const cell = (terminal as MeasuredTerminal)._core._renderService
        .dimensions.device.cell;
      if (cell.width <= 0 || cell.height <= 0) return;
      const scrollbarWidth =
        element.querySelector(".scrollbar.vertical")?.getBoundingClientRect()
          .width ?? 0;
      const next: Dimensions = [
        Math.max(
          MIN_COLUMNS,
          Math.min(
            TERMINAL_MAX_COLUMNS,
            Math.floor(
              ((element.clientWidth - scrollbarWidth) * dpr) / cell.width,
            ),
          ),
        ),
        Math.max(
          MIN_ROWS,
          Math.min(
            TERMINAL_MAX_ROWS,
            Math.floor((element.clientHeight * dpr) / cell.height),
          ),
        ),
      ];
      if (
        !fitRequired &&
        terminal.cols === next[0] &&
        terminal.rows === next[1]
      )
        return;
      terminal.resize(...next);
      fitRequired = false;
      latestResize = next;
      if (!resizeActive) void drainResizes();
    };
    const palette = window.matchMedia?.(FORCED_COLORS_QUERY);
    const followTheme = () => {
      if (!showing) return;
      fitRequired = true;
      applyTheme();
      refreshDimensions();
    };
    const observer = new ResizeObserver(refreshDimensions);
    const unsubscribeSettings = useEditorSettingsStore.subscribe(followTheme);
    displayRef.current = (show) => {
      showing = show;
      options.cursorBlink = show;
      const eventFn = show ? "addEventListener" : "removeEventListener";
      palette?.[eventFn]("change", followTheme);
      window[eventFn]("resize", refreshDimensions);
      if (!show) {
        observer.disconnect();
        latestResize = null;
        return;
      }
      observer.observe(element);
      resumeRead?.();
      resumeRead = null;
      followTheme();
      terminal.focus();
    };
    void pollOutput();
    return () => {
      stopped = true;
      resumeRead?.();
      unsubscribeSettings();
      displayRef.current?.(false);
      displayRef.current = null;
      terminal.dispose();
    };
  }, [ended, scope, session]);

  useEffect(() => {
    displayRef.current?.(visible);
  }, [visible, ended, scope, session]);

  return (
    <div className="terminal-dock__viewport" hidden={!visible}>
      <div className="terminal-dock__screen" ref={screenRef} />
    </div>
  );
}
