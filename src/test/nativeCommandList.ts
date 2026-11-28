/**
 * The command names in a `tauri::generate_handler![...]` list, read from the
 * Rust source. Attributes (`#[cfg(...)]`, nested brackets and commas
 * included) and comments are removed before entries are split, and every
 * entry must be a Rust path, so a parsing slip fails loudly instead of
 * admitting a bogus command.
 */
const RUST_PATH = /^[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*$/u;

function withoutAttributesAndComments(source: string): string {
  let out = "";
  for (let index = 0; index < source.length;) {
    if (source.startsWith("//", index)) {
      const end = source.indexOf("\n", index);
      index = end < 0 ? source.length : end;
    } else if (source.startsWith("/*", index)) {
      const end = source.indexOf("*/", index + 2);
      if (end < 0) throw new Error("unterminated block comment");
      index = end + 2;
    } else if (source.startsWith("#[", index)) {
      let depth = 0;
      let cursor = index + 1;
      for (; cursor < source.length; cursor++) {
        if (source[cursor] === "[") depth++;
        else if (source[cursor] === "]" && --depth === 0) break;
      }
      if (depth !== 0) throw new Error("unterminated attribute");
      index = cursor + 1;
    } else {
      out += source[index++];
    }
  }
  return out;
}

export function parseCommandList(source: string): string[] {
  const start = source.indexOf("generate_handler![");
  if (start < 0) throw new Error("no generate_handler! list found");
  const body = withoutAttributesAndComments(
    source.slice(start + "generate_handler![".length),
  );
  const end = body.indexOf("]");
  if (end < 0) throw new Error("unterminated generate_handler! list");
  return body
    .slice(0, end)
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((path) => {
      if (!RUST_PATH.test(path))
        throw new Error(`not a command path: ${JSON.stringify(path)}`);
      return path.split("::").pop() as string;
    });
}
