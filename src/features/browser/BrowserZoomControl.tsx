import { useEffect, useRef, useState, type RefObject } from "react";

import { browserZoom } from "../../ports/nativeBrowserPort";
import { browserErrorMessage } from "./browserTabEvents";

const STOPS = [25, 50, 75, 100, 125, 150, 175, 200, 250, 300, 400, 500];
const clamp = (n: number) => Math.max(25, Math.min(500, Math.round(n)));

export function useBrowserZoomController(
  tabId: string,
  zoomPercent: number,
  liveSnapshotRef: RefObject<((snapshot: string) => void) | null>,
  onZoomChange: (percent: number) => void,
  onError: (message: string | null) => void,
) {
  const qRef = useRef({ next: 0, busy: false });
  useEffect(
    () => () => {
      qRef.current = { next: 0, busy: false };
    },
    [tabId],
  );

  const setZoom = (raw: number) => {
    const q = qRef.current;
    q.next = clamp(raw);
    onZoomChange(q.next);
    if (q.busy) return;
    q.busy = true;
    void (async () => {
      try {
        while (q.next && qRef.current === q) {
          const target = q.next;
          q.next = 0;
          onError(null);
          const snap = await browserZoom(tabId, target);
          if (qRef.current === q && typeof snap === "string")
            liveSnapshotRef.current?.(snap);
        }
      } catch (e) {
        if (qRef.current === q) onError(browserErrorMessage(e));
      } finally {
        q.busy = false;
      }
    })();
  };

  return {
    setZoom,
    changeZoom: (d: number) =>
      setZoom(
        d === 25
          ? (STOPS.find((s) => s > zoomPercent) ?? 500)
          : d === -25
            ? (STOPS.filter((s) => s < zoomPercent).at(-1) ?? 25)
            : zoomPercent + d,
      ),
  };
}

export function BrowserZoomMenuRow({
  zoom,
  disabled,
  menuOpen,
  onStep,
  onSet,
  onReset,
}: {
  zoom: number;
  disabled: boolean;
  menuOpen: boolean;
  onStep: (delta: number) => void;
  onSet: (percent: number) => void;
  onReset: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  if (!menuOpen && draft !== null) setDraft(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => {
    if (!menuOpen) clearTimeout(timer.current);
    return () => clearTimeout(timer.current);
  }, [menuOpen]);

  const btn = (label: string, text: string, off: boolean, fn: () => void) => (
    <button
      type="button"
      role="menuitem"
      aria-label={label}
      disabled={off}
      onClick={() => {
        clearTimeout(timer.current);
        setDraft(null);
        fn();
      }}
    >
      {text}
    </button>
  );

  return (
    <div className="browser-surface__menu-zoom">
      <span>Zoom</span>
      {btn("Zoom out", "−", disabled || zoom <= 25, () => onStep(-25))}
      <label>
        <input
          type="text"
          inputMode="numeric"
          aria-label="Zoom percent"
          disabled={disabled}
          value={draft ?? String(zoom)}
          onFocus={(e) => {
            setDraft(String(zoom));
            e.currentTarget.select();
          }}
          onChange={(e) => {
            const digits = e.target.value.replace(/\D/g, "").slice(0, 3);
            setDraft(digits);
            clearTimeout(timer.current);
            const n = Number(digits);
            if (n >= 25 && n <= 500)
              timer.current = setTimeout(() => onSet(n), 150);
          }}
          onBlur={() => {
            clearTimeout(timer.current);
            if (draft) {
              const n = clamp(Number(draft));
              if (n !== zoom) onSet(n);
            }
            setDraft(null);
          }}
          onKeyDown={(e) => {
            const k = e.key;
            if (k !== "Enter" && k !== "ArrowUp" && k !== "ArrowDown") return;
            e.preventDefault();
            clearTimeout(timer.current);
            if (k === "Enter" && !draft) return;
            const next = clamp(
              (draft ? Number(draft) : zoom) +
                (k === "ArrowUp" ? 5 : k === "ArrowDown" ? -5 : 0),
            );
            onSet(next);
            setDraft(String(next));
          }}
        />
        <span aria-hidden="true">%</span>
      </label>
      {btn("Zoom in", "+", disabled || zoom >= 500, () => onStep(25))}
      {btn("Reset zoom", "↺", disabled, onReset)}
    </div>
  );
}
