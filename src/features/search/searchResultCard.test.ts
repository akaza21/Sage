import { describe, expect, it } from "vitest";

import { searchResultFileName } from "./workspaceSearchHighlight";

describe("searchResultFileName", () => {
  it("shows the basename for search result cards", () => {
    expect(searchResultFileName("src/main.ts")).toBe("main.ts");
    expect(searchResultFileName("src\\main.ts")).toBe("main.ts");
    expect(searchResultFileName("README.md")).toBe("README.md");
    expect(searchResultFileName("")).toBe("");
  });
});
