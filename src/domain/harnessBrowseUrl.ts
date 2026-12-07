import { utf8ByteLength } from "./text";

const MAX_HARNESS_BROWSE_URL_BYTES = 2048;
export type HarnessBrowseUrl = { href: string };
const URL_IN_TEXT = /https?:\/\/[^\s<>"'`]+/gu;

export function admitHarnessBrowseUrl(raw: string): HarnessBrowseUrl | null {
  if (
    !raw ||
    utf8ByteLength(raw) > MAX_HARNESS_BROWSE_URL_BYTES ||
    // eslint-disable-next-line no-control-regex -- rejects ASCII control characters in browse URLs
    /[\0-\x1f\x7f]/.test(raw)
  )
    return null;
  let p: URL;
  try {
    p = new URL(raw);
  } catch {
    return null;
  }
  if (
    !/^https?:$/.test(p.protocol) ||
    p.username ||
    p.password ||
    !p.port ||
    !(
      p.hostname === "127.0.0.1" ||
      p.hostname === "[::1]" ||
      p.hostname === "::1"
    )
  )
    return null;
  const host = p.hostname === "::1" ? "[::1]" : p.hostname;
  return {
    href: `${p.protocol}//${host}:${p.port}${p.pathname}${p.search}${p.hash}`,
  };
}

export function extractAdmittedBrowseUrl(
  text: string,
): HarnessBrowseUrl | null {
  if (!text || utf8ByteLength(text) > MAX_HARNESS_BROWSE_URL_BYTES) return null;
  for (const m of (text.match(URL_IN_TEXT) ?? []).slice(0, 8)) {
    const admitted = admitHarnessBrowseUrl(m.replace(/[.,);]+$/u, ""));
    if (admitted) return admitted;
  }
  return null;
}
