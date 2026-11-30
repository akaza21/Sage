import { decodeBase64 } from "../../domain/text";
import { browserCaptureScreenshot } from "../../ports/nativeBrowserPort";

export async function copyPngToClipboard(pngBase64: string): Promise<void> {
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
