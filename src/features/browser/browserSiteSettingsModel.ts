import { isRecord } from "../../domain/guards";
import type { BrowserPermissionKind } from "../../ports/nativeBrowserPort";
import type {
  BrowserSiteSetting,
  BrowserSiteSettingsView,
} from "../../ports/nativeBrowserSiteSettingsPort";

/** Rust keeps at most this many saved answers (`MAX_SITE_PERMISSIONS`). */
export const MAX_SITE_SETTINGS = 256;
const MAX_ORIGIN_LENGTH = 512;

export const SITE_PERMISSION_LABELS: Readonly<
  Record<BrowserPermissionKind, string>
> = Object.freeze({
  camera: "Camera",
  microphone: "Microphone",
  geolocation: "Location",
  notifications: "Notifications",
  clipboardRead: "Clipboard",
});

function isKind(value: unknown): value is BrowserPermissionKind {
  return (
    typeof value === "string" && Object.hasOwn(SITE_PERMISSION_LABELS, value)
  );
}

const ORIGIN = /^https?:\/\/[^/?#\s]+$/;

function isOrigin(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= MAX_ORIGIN_LENGTH &&
    ORIGIN.test(value)
  );
}

function admitOne(input: unknown): BrowserSiteSetting | null {
  if (!isRecord(input)) return null;
  const { origin, kind, decision } = input;
  return isOrigin(origin) &&
    isKind(kind) &&
    (decision === "allow" || decision === "deny")
    ? { origin, kind, decision }
    : null;
}

export function admitBrowserSiteSettings(input: unknown): BrowserSiteSetting[] {
  return Array.isArray(input)
    ? input
        .slice(0, MAX_SITE_SETTINGS)
        .map(admitOne)
        .filter((row): row is BrowserSiteSetting => row !== null)
    : [];
}

export function admitSiteOrigins(input: unknown): string[] {
  return Array.isArray(input)
    ? input.slice(0, MAX_SITE_SETTINGS).filter(isOrigin)
    : [];
}

export function admitSiteSettingsView(input: unknown): BrowserSiteSettingsView {
  const source = isRecord(input) ? input : {};
  return {
    settings: admitBrowserSiteSettings(source.settings),
    staleSites: admitSiteOrigins(source.staleSites),
  };
}
