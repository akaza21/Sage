import { decodeBase64 } from "../../../domain/text";
import type { BrowserHistoryHighlights } from "../../../ports/nativeBrowserHistoryPort";
import { browserCaptureScreenshot } from "../../../ports/nativeBrowserPort";
import { invokeNative } from "../../../ports/nativeInvoke";

/**
 * The browser feature's native commands (FE-16) that the shared browser ports
 * do not already cover: page screenshots to the clipboard, annotation frames
 * and the new-tab page's history highlights.
 */

async function copyPngToClipboard(pngBase64: string): Promise<void> {
  if (!pngBase64.startsWith("iVBORw0KGgo") || pngBase64.length > 2_000_000) {
    throw new Error("invalid screenshot result");
  }
  if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") {
    throw new Error("image clipboard unavailable");
  }
  await navigator.clipboard.write([
    new ClipboardItem({
      "image/png": new Blob([decodeBase64(pngBase64)], { type: "image/png" }),
    }),
  ]);
}

export async function copyPageScreenshot(
  tabId: string,
  revision: string,
  isCurrent: () => boolean,
) {
  if (!isCurrent()) return false;
  const screenshot = await browserCaptureScreenshot(tabId, revision);
  if (!isCurrent()) return false;
  await copyPngToClipboard(screenshot.pngBase64);
  return isCurrent();
}

export interface BrowserAnnotateFrame {
  jpegBase64: string;
  width: number;
  height: number;
}

export function browserAnnotateFrame(
  tabId: string,
): Promise<BrowserAnnotateFrame> {
  return invokeNative("browser_control", { tabId, action: "annotateFrame" });
}

export function browserAnnotateConfirm(
  tabId: string,
  ordinal: number,
  comment: string,
): Promise<unknown> {
  return invokeNative("browser_control", {
    tabId,
    action: "annotateConfirm",
    ordinal,
    comment,
  });
}

/** The new-tab page's most frequent and most recent history entries. */
export function browserHistoryHighlights(
  frequentLimit: number,
  recentLimit: number,
): Promise<BrowserHistoryHighlights> {
  return invokeNative<BrowserHistoryHighlights>("browser_history_highlights", {
    query: { frequentLimit, recentLimit },
  });
}
