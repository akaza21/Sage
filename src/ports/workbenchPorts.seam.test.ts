import { describe, expect, it } from "vitest";

import {
  selectOpenProject,
  selectProjectSwitchBlocked,
} from "../app/workbenchSelectors";
import type { WorkbenchState } from "../app/store";

describe("S0.3 workbench port seam", () => {
  it("exposes named store selectors so features do not expand aggregate store", () => {
    const state = {
      project: { id: "p", name: "P", roots: [] },
      projectTransitioning: false,
      sending: false,
      chatUiById: {},
    } as unknown as WorkbenchState;
    expect(selectOpenProject(state)?.id).toBe("p");
    expect(selectProjectSwitchBlocked(state)).toBe(false);
    expect(
      selectProjectSwitchBlocked({
        ...state,
        chatUiById: { "chat:a": { sending: true, modeChanging: false } },
      } as unknown as WorkbenchState),
    ).toBe(true);
  });
});
