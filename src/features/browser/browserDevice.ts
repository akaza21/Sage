import presets from "./browserDevicePresets.json";

export interface BrowserDeviceSize {
  preset: string;
  width: number;
  height: number;
}

export interface BrowserDeviceArea {
  width: number;
  height: number;
}

export const RESPONSIVE = "responsive";
export const MIN_DEVICE_SIDE = 50;
export const MAX_DEVICE_SIDE = 3840;
const MIN_SCALE_PERCENT = 10;
/** The gutter beside and below the device, where its resize handles sit
 * (18 px, with the page flush under the device toolbar). */
const GUTTER_SIDE = 18;
const GUTTER_TOP = 0;
const GUTTER_BOTTOM = 18;

export function clampDeviceSide(value: number): number {
  if (!Number.isFinite(value)) return MIN_DEVICE_SIDE;
  return Math.min(
    MAX_DEVICE_SIDE,
    Math.max(MIN_DEVICE_SIDE, Math.round(value)),
  );
}

export function deviceArea(frame: BrowserDeviceArea): BrowserDeviceArea {
  return {
    width: Math.max(0, Math.floor(frame.width - 2 * GUTTER_SIDE)),
    height: Math.max(0, Math.floor(frame.height - GUTTER_TOP - GUTTER_BOTTOM)),
  };
}

export function responsiveDevice(area: BrowserDeviceArea): BrowserDeviceSize {
  return {
    preset: RESPONSIVE,
    width: clampDeviceSide(area.width),
    height: clampDeviceSide(area.height),
  };
}

export function rotateDevice(current: BrowserDeviceSize): BrowserDeviceSize {
  return { ...current, width: current.height, height: current.width };
}

export function fitScalePercent(
  size: BrowserDeviceSize,
  area: BrowserDeviceArea,
): number | null {
  if (area.width < 1 || area.height < 1) return null;
  const fit = Math.min(
    100,
    (area.width * 100) / size.width,
    (area.height * 100) / size.height,
  );
  return Math.max(MIN_SCALE_PERCENT, Math.floor(fit));
}

export function drawnDeviceSize(
  size: BrowserDeviceSize,
  scalePercent: number,
): BrowserDeviceArea {
  return {
    width: Math.max(1, Math.round((size.width * scalePercent) / 100)),
    height: Math.max(1, Math.round((size.height * scalePercent) / 100)),
  };
}

/** A device toolbar preset. Rust holds the same list with each device's
 * scale factor, touch and user agent, and admits only these ids and sizes. */
interface BrowserDevicePreset {
  id: string;
  label: string;
  /** Zero for Responsive, whose size is free. */
  width: number;
  height: number;
}

export const DEVICE_PRESETS: readonly BrowserDevicePreset[] = presets;

function devicePreset(id: string): BrowserDevicePreset | undefined {
  return DEVICE_PRESETS.find((preset) => preset.id === id);
}

export function selectDevicePreset(
  current: BrowserDeviceSize,
  id: string,
): BrowserDeviceSize {
  const preset = devicePreset(id);
  if (!preset) return current;
  if (preset.id === RESPONSIVE) return { ...current, preset: RESPONSIVE };
  const landscape = current.width > current.height;
  const [short, long] = [
    Math.min(preset.width, preset.height),
    Math.max(preset.width, preset.height),
  ];
  return landscape
    ? { preset: preset.id, width: long, height: short }
    : { preset: preset.id, width: short, height: long };
}
