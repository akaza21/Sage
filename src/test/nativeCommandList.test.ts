import { expect, it } from "vitest";

import ipcCommandsSource from "../../src-tauri/src/ipc_commands.rs?raw";
import { parseCommandList } from "./nativeCommandList";

it("reads the real handler list, attributes and all, as command names", () => {
  const names = parseCommandList(ipcCommandsSource);
  // Both sit behind attributes, one of them nested with a comma inside.
  expect(names).toContain("set_window_caption_controls");
  expect(names).toContain("get_codex_runtime_identity");
  expect(names).toContain("browser_reset_download_folder");
  expect(names.every((name) => /^[a-z_][a-z0-9_]*$/u.test(name))).toBe(true);
});

it("drops nested attributes and comments before splitting entries", () => {
  const source = `generate_handler![
    a::first,
    // a::commented_out,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    b::second,
    /* c::blocked, */ third
  ];`;
  expect(parseCommandList(source)).toEqual(["first", "second", "third"]);
});

it("refuses an entry that is not a Rust path", () => {
  expect(() =>
    parseCommandList("generate_handler![a::ok, cfg(debug) b::bad];"),
  ).toThrow('not a command path: "cfg(debug) b::bad"');
});
