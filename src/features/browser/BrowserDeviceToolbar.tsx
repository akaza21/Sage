import { useEffect, useRef, useState, type PointerEvent } from "react";
import { RotateCcw, X } from "../../ui/leanIcons";
import { beginResize } from "../../ui/resizeSession";
import {
  clampDeviceSide,
  DEVICE_PRESETS,
  MAX_DEVICE_SIDE,
  MIN_DEVICE_SIDE,
  RESPONSIVE,
  rotateDevice,
  selectDevicePreset,
  type BrowserDeviceSize,
} from "./browserDevice";
import "./browser-device.css";

interface ToolbarProps {
  size: BrowserDeviceSize;
  scalePercent: number | null;
  /** A reset step failed: the page may not match this size. */
  unconfirmed: boolean;
  onChange: (size: BrowserDeviceSize) => void;
  onClose: () => void;
}

export function BrowserDeviceToolbar({
  size,
  scalePercent,
  unconfirmed,
  onChange,
  onClose,
}: ToolbarProps) {
  const responsive = size.preset === RESPONSIVE;
  return (
    <div
      className="browser-device-toolbar"
      role="toolbar"
      aria-label="Device toolbar"
    >
      <label className="browser-device-toolbar__preset">
        <span>Dimensions:</span>
        <select
          value={size.preset}
          onChange={(event) =>
            onChange(selectDevicePreset(size, event.target.value))
          }
        >
          {DEVICE_PRESETS.map((preset) => (
            <option key={preset.id} value={preset.id}>
              {preset.label}
            </option>
          ))}
        </select>
      </label>
      <div className="browser-device-toolbar__size">
        <DeviceSideInput
          label="Width"
          value={size.width}
          editable={responsive}
          onCommit={(width) => onChange({ ...size, width })}
        />
        <span aria-hidden="true">×</span>
        <DeviceSideInput
          label="Height"
          value={size.height}
          editable={responsive}
          onCommit={(height) => onChange({ ...size, height })}
        />
        <button
          type="button"
          aria-label="Rotate"
          title="Rotate"
          onClick={() => onChange(rotateDevice(size))}
        >
          <RotateCcw size={14} aria-hidden="true" />
        </button>
        <span
          className="browser-device-toolbar__scale"
          role={unconfirmed ? "status" : undefined}
          title={
            unconfirmed
              ? "A reset failed, so the page may not match this size"
              : "Scaled to fit the pane"
          }
        >
          {unconfirmed
            ? "Unconfirmed"
            : scalePercent === null
              ? "–"
              : `${scalePercent}%`}
        </span>
      </div>
      <button
        type="button"
        className="browser-device-toolbar__close"
        aria-label="Close device toolbar"
        title="Close device toolbar"
        onClick={onClose}
      >
        <X size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

function DeviceSideInput({
  label,
  value,
  editable,
  onCommit,
}: {
  label: string;
  value: number;
  editable: boolean;
  onCommit: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = () => {
    if (draft === null) return;
    setDraft(null);
    const parsed = Number.parseInt(draft, 10);
    if (Number.isFinite(parsed) && clampDeviceSide(parsed) !== value)
      onCommit(clampDeviceSide(parsed));
  };
  return (
    <input
      aria-label={label}
      type="number"
      inputMode="numeric"
      min={MIN_DEVICE_SIDE}
      max={MAX_DEVICE_SIDE}
      readOnly={!editable}
      value={draft ?? String(value)}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => {
        if (event.key === "Enter") commit();
        if (event.key === "Escape" && draft !== null) {
          event.stopPropagation();
          setDraft(null);
        }
      }}
    />
  );
}

type Edge = "left" | "right" | "bottom" | "bottom-left" | "bottom-right";
const EDGE_CURSORS: Partial<Record<Edge, string>> = {
  bottom: "ns",
  "bottom-left": "nesw",
  "bottom-right": "nwse",
};

/**
 * The device stays centred, so a side handle changes the width by twice its
 * travel.
 */
export function BrowserDeviceHandles({
  size,
  scalePercent,
  onChange,
}: {
  size: BrowserDeviceSize;
  scalePercent: number;
  onChange: (size: BrowserDeviceSize) => void;
}) {
  const drag = useRef<{
    id: number;
    edge: Edge;
    x: number;
    y: number;
    size: BrowserDeviceSize;
    scale: number;
    f: number;
    q: BrowserDeviceSize | null;
    end: (() => void) | null;
  } | null>(null);
  const stop = (flush: boolean) => {
    const c = drag.current;
    if (!c) return;
    drag.current = null;
    cancelAnimationFrame(c.f);
    if (flush && c.q) onChange(c.q);
    c.end?.();
  };
  useEffect(() => () => stop(false), []);
  if (size.preset !== RESPONSIVE) return null;
  const start = (event: PointerEvent<HTMLDivElement>) => {
    const edge = event.currentTarget.dataset.edge as Edge | undefined;
    if (!edge || event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    stop(false);
    drag.current = {
      id: event.pointerId,
      edge,
      x: event.clientX,
      y: event.clientY,
      size,
      scale: scalePercent / 100,
      f: 0,
      q: null,
      end: beginResize(`${EDGE_CURSORS[edge] ?? "ew"}-resize`),
    };
  };
  const move = (event: PointerEvent<HTMLDivElement>) => {
    const c = drag.current;
    if (!c || c.id !== event.pointerId) return;
    const dx = (event.clientX - c.x) / c.scale;
    const dy = (event.clientY - c.y) / c.scale;
    const h = c.edge.endsWith("left")
      ? -2 * dx
      : c.edge.endsWith("right")
        ? 2 * dx
        : 0;
    c.q = {
      preset: RESPONSIVE,
      width: clampDeviceSide(c.size.width + h),
      height: clampDeviceSide(
        c.size.height + (c.edge.startsWith("bottom") ? dy : 0),
      ),
    };
    c.f ||= requestAnimationFrame(() => {
      c.f = 0;
      const next = c.q;
      c.q = null;
      if (next) onChange(next);
    });
  };
  const end = (event: PointerEvent<HTMLDivElement>) => {
    if (drag.current?.id === event.pointerId) stop(true);
  };
  return (
    ["left", "right", "bottom", "bottom-left", "bottom-right"] as const
  ).map((edge) => (
    <div
      key={edge}
      aria-hidden="true"
      data-edge={edge}
      className={`browser-device-handle browser-device-handle--${edge}`}
      onPointerDown={start}
      onPointerMove={move}
      onPointerUp={end}
      onPointerCancel={end}
      onLostPointerCapture={end}
    />
  ));
}
