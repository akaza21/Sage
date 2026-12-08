// Quick Open's request and response shapes, matching the native
// `quick_open_query` command, and the parsing around them.

import { truncateUtf8 } from "../../domain/text";

export {
  QUICK_OPEN_LIMIT,
  type QuickOpenMatch,
  type QuickOpenResponse,
} from "./api/quickOpenGateway";
/** The native command takes at most this many query bytes. */
const MAX_QUERY_BYTES = 1024;

export { nextWorkbenchQuickOpenStamp as nextQuickOpenStamp } from "../../shared/state/workbenchSlots";

export function parseQuickOpenInput(text: string): {
  query: string;
  line: number | null;
  column: number | null;
} {
  // A ":" being typed is already a suffix, so `name:` asks for `name`.
  const suffix = /:(\d{0,9})(?::(\d{0,9}))?\s*$/u.exec(text);
  const query = truncateUtf8(
    (suffix ? text.slice(0, suffix.index) : text).trim(),
    MAX_QUERY_BYTES,
  );
  const line = suffix?.[1] ? Number(suffix[1]) : null;
  const column = suffix?.[2] ? Number(suffix[2]) : null;
  return {
    query,
    line: line && line > 0 ? line : null,
    column: column && column > 0 ? column : null,
  };
}

export function highlightRuns(
  text: string,
  offset: number,
  positions: readonly number[],
): Array<{ text: string; matched: boolean }> {
  const matched = new Set(positions);
  const runs: Array<{ text: string; matched: boolean }> = [];
  let index = offset;
  // By code point, so an emoji is never split across two runs.
  for (const character of text) {
    let isMatch = false;
    for (let unit = 0; unit < character.length; unit += 1) {
      isMatch ||= matched.has(index + unit);
    }
    index += character.length;
    const last = runs.at(-1);
    if (last && last.matched === isMatch) last.text += character;
    else runs.push({ text: character, matched: isMatch });
  }
  return runs;
}

/** A literal "+" key ("Ctrl++") stays a key of its own. */
export function shortcutKeys(label: string): string[] {
  return label.split(/\+(?=.)/).filter(Boolean);
}
