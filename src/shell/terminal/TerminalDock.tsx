import { useEffect, useEffectEvent, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

import { useEditorSettingsStore } from "../../features/settings";
import { observeResizeSettled } from "../../ui/resizeSession";
import {
  readUserTerminal,
  resizeUserTerminal,
  subscribeUserTerminalOutput,
  TERMINAL_INPUT_BYTES,
  TERMINAL_MAX_COLUMNS,
  TERMINAL_MAX_ROWS,
  terminalErrorLabel,
  writeUserTerminal,
  type UserTerminalPage,
  type UserTerminalScope,
  type UserTerminalSession,
} from "../../services/userTerminalDesktop";
import { utf8ByteLength } from "../../domain/text";
import { withStyleNonce } from "../../ports/nativePasswordsPort";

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
  const isEnded = useEffectEvent(() => ended);
  const displayRef = useRef<((visible: boolean) => void) | null>(null);

  useEffect(() => {
    const element = screenRef.current;
    if (!element) return;
    let stopped = false;
    let showing = false;
    let sessionEnded = isEnded();
    let pendingInput = "";
    let inputSending = false;
    let resizeActive = false;
    let latestResize: Dimensions | null = null;
    let observedPixelRatio = devicePixelRatio;
    let fitRequired = true;
    let unlistenPush: (() => void) | null = null;
    let sync: (() => void) | undefined;
    let cursor = "0";
    let q: Promise<unknown> = Promise.resolve();
    const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
    const enqueue = (fn: () => unknown) => {
      q = q.then(() => !stopped && showing && fn());
    };
    const terminal = new Terminal({
      scrollback: 1_000,
      lineHeight: 1.3,
    });
    const opts = terminal.options;
    withStyleNonce(element.ownerDocument, () => terminal.open(element));

    const errCode = (e: unknown) => (e as { code?: unknown } | null)?.code;
    const fail = (error: unknown, isEnd?: boolean) => {
      if (!stopped) reportStatus(terminalErrorLabel(error), isEnd);
    };
    const writePage = (p: UserTerminalPage) => {
      if (p.truncated)
        terminal.write("\r\n[Earlier terminal output was truncated]\r\n");
      cursor = p.nextCursor;
      if (p.bytes.length) terminal.write(p.bytes);
    };
    const pump = async (): Promise<void> => {
      while (!stopped && showing) {
        try {
          const p = await readUserTerminal(
            scope,
            session,
            cursor,
            !unlistenPush,
          );
          if (
            stopped ||
            !showing ||
            (unlistenPush && !p.bytes.length && !p.truncated)
          )
            return;
          writePage(p);
        } catch (e) {
          if (errCode(e) !== "busy") return fail(e);
          await sleep(100);
        }
      }
    };
    const ready = () => (sync = () => enqueue(pump))();
    void subscribeUserTerminalOutput(session, (c) =>
      enqueue(
        () =>
          +c.nextCursor > +cursor &&
          (c.cursor === cursor ? writePage(c) : pump()),
      ),
    ).then(
      (stop) => (stopped ? stop() : ((unlistenPush = stop), ready())),
      ready,
    );

    const drainResizes = async (): Promise<void> => {
      resizeActive = true;
      for (let next; (next = latestResize) && !stopped;) {
        latestResize = null;
        try {
          await resizeUserTerminal(scope, session, ...next);
        } catch (error) {
          if (!latestResize) fail(error);
        }
      }
      resizeActive = false;
    };

    const drainInput = async (): Promise<void> => {
      inputSending = true;
      while (pendingInput && !stopped && !sessionEnded) {
        const chunk = pendingInput;
        pendingInput = "";
        const deadline = Date.now() + 10_000;
        // Keep offering busy input up to 10s with 50..500ms exponential backoff.
        for (let d = 50; !stopped; d = Math.min(d * 2, 500)) {
          try {
            await writeUserTerminal(scope, session, chunk);
            break;
          } catch (error) {
            const code = errCode(error);
            if (code !== "busy" || stopped || Date.now() >= deadline) {
              pendingInput = "";
              fail(error, (sessionEnded = code === "ended"));
              break;
            }
            await sleep(d);
          }
        }
      }
      inputSending = false;
    };

    const alive = () => !stopped && !sessionEnded && !isEnded();
    // The terminal owns its event emitters and disposes their listeners with it.
    terminal.onData((data) => {
      if (!showing || !data || !alive()) return;
      if (utf8ByteLength(pendingInput + data) > TERMINAL_INPUT_BYTES) {
        return reportStatus(
          "Input was not sent: terminal input buffer limit reached.",
        );
      }
      pendingInput += data;
      if (!inputSending) void drainInput();
    });
    const refreshDimensions = () => {
      const { clientWidth: w, clientHeight: h } = element;
      if (stopped || !showing || !w || !h) return;
      const dpr = devicePixelRatio;
      if (dpr !== observedPixelRatio) {
        observedPixelRatio = dpr;
        terminal.refresh(0, terminal.rows - 1);
      }
      const { width: cw, height: ch } = (terminal as MeasuredTerminal)._core
        ._renderService.dimensions.device.cell;
      if (cw <= 0 || ch <= 0) return;
      const sb =
        element.querySelector(".scrollbar.vertical")?.getBoundingClientRect()
          .width ?? 0;
      const next: Dimensions = [
        Math.max(
          2,
          Math.min(TERMINAL_MAX_COLUMNS, (((w - sb) * dpr) / cw) | 0),
        ),
        Math.max(1, Math.min(TERMINAL_MAX_ROWS, ((h * dpr) / ch) | 0)),
      ];
      if (
        fitRequired ||
        terminal.cols !== next[0] ||
        terminal.rows !== next[1]
      ) {
        terminal.resize(...next);
        fitRequired = false;
        latestResize = next;
        if (!resizeActive) void drainResizes();
      }
    };
    const palette = matchMedia?.("(forced-colors: active)");
    const followTheme = () => {
      if (!showing) return;
      fitRequired = true;
      const s = getComputedStyle(document.documentElement);
      const t = (k: string) => s.getPropertyValue(`--${k}`).trim() || undefined;
      const fg = t("color-text-primary");
      opts.fontFamily = t("font-family-mono") ?? opts.fontFamily;
      opts.fontSize =
        useEditorSettingsStore.getState().settings["terminal.fontSize"];
      opts.theme = {
        background: t("color-canvas"),
        foreground: fg,
        cursor: fg,
        selectionBackground: t("color-selection"),
      };
      refreshDimensions();
    };
    let unobserveResize: (() => void) | null = null;
    const unsubscribeSettings = useEditorSettingsStore.subscribe(followTheme);
    (element as unknown as { __t?: unknown }).__t = [terminal, alive];
    const setShow = (show: boolean) => {
      showing = show;
      opts.cursorBlink = false;
      const ev = show ? "addEventListener" : "removeEventListener";
      palette?.[ev]("change", followTheme);
      self[ev]("resize", refreshDimensions);
      if (show) {
        unobserveResize ??= observeResizeSettled(element, refreshDimensions);
        sync?.();
        followTheme();
        if (terminal.rows > 0) terminal.refresh(0, terminal.rows - 1);
        requestAnimationFrame(() => !stopped && showing && followTheme());
        terminal.focus();
      } else {
        unobserveResize?.();
        unobserveResize = null;
        latestResize = null;
      }
    };
    displayRef.current = setShow;
    return () => {
      stopped = true;
      unsubscribeSettings();
      unlistenPush?.();
      setShow(false);
      terminal.dispose();
    };
  }, [scope, session]);

  useEffect(() => {
    displayRef.current?.(visible);
  }, [visible, scope, session]);

  return (
    <div className="terminal-dock__viewport" hidden={!visible}>
      <div className="terminal-dock__screen" ref={screenRef} />
    </div>
  );
}
