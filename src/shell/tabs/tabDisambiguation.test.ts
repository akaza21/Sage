import { describe, expect, it } from "vitest";
import type { WorkbenchTab } from "../../domain/chat";
import { disambiguateTabFolders } from "../state/tabStripSelectors";

function makeTab(
  id: string,
  kind: WorkbenchTab["kind"],
  title: string,
  relativePath: string,
): WorkbenchTab {
  return {
    id,
    kind,
    title,
    position: 0,
    pinned: false,
    dirty: false,
    resource: { rootId: "root-1", relativePath },
  };
}

describe("disambiguateTabFolders", () => {
  it("omits hints for unique basenames and computes shortest unique trailing folders for duplicates", () => {
    const hints = disambiguateTabFolders([
      makeTab("1", "file", "index.ts", "src/app/index.ts"),
      makeTab("2", "file", "index.ts", "src/domain/index.ts"),
      makeTab("3", "file", "unique.ts", "src/utils/unique.ts"),
      makeTab("4", "diff", "index.ts", "src/app/index.ts"),
    ]);
    expect(hints.get("1")).toBe("app");
    expect(hints.get("2")).toBe("domain");
    expect(hints.has("3")).toBe(false);
    // Single diff named index.ts is distinct from file tabs
    expect(hints.has("4")).toBe(false);
  });

  it("extends trailing path depth when immediate parent folders collide", () => {
    const hints = disambiguateTabFolders([
      makeTab("a", "file", "mod.rs", "crates/a/src/mod.rs"),
      makeTab("b", "file", "mod.rs", "crates/b/src/mod.rs"),
    ]);
    expect(hints.get("a")).toBe("a/src");
    expect(hints.get("b")).toBe("b/src");
  });
});
