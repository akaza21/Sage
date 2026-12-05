import { describe, expect, it } from "vitest";

import {
  sessionRailGitLabel,
  sessionRailLive,
  sessionRailPill,
  sessionRailStatusLabel,
  sessionRailUnreadVisible,
} from "./sessionRail";

describe("sessionRailStatusLabel", () => {
  it("uses compact session-card status lines", () => {
    expect(sessionRailStatusLabel("working")).toBe("Working…");
    expect(sessionRailStatusLabel("waiting")).toBe("Waiting");
    expect(sessionRailStatusLabel("complete")).toBe("Done");
  });

  it("names a chat waiting on a permission Awaiting approval", () => {
    expect(sessionRailPill(false, "approval")).toBe("Awaiting approval");
    expect(sessionRailPill(true)).toBe("Awaiting approval");
    expect(sessionRailPill(false)).toBe("");
    expect(sessionRailStatusLabel("failed")).toBe("Failed");
    expect(sessionRailStatusLabel("idle")).toBe("");
    expect(sessionRailStatusLabel(undefined)).toBe("");
  });
});

describe("sessionRailUnreadVisible", () => {
  it("hides the rail dot on the focused session", () => {
    expect(
      sessionRailUnreadVisible({
        focused: true,
        status: "working",
        readThrough: undefined,
      }),
    ).toBe(false);
  });

  it("shows the rail dot on an unfocused working or waiting session", () => {
    expect(sessionRailLive("working")).toBe(true);
    expect(sessionRailLive("waiting")).toBe(true);
    expect(
      sessionRailUnreadVisible({
        focused: false,
        status: "working",
        readThrough: undefined,
      }),
    ).toBe(true);
    expect(
      sessionRailUnreadVisible({
        focused: false,
        status: "waiting",
        readThrough: 100,
      }),
    ).toBe(true);
  });

  it("hides the rail dot on a never-started idle session", () => {
    expect(
      sessionRailUnreadVisible({
        focused: false,
        status: "idle",
        readThrough: undefined,
      }),
    ).toBe(false);
  });

  it("keeps the rail dot after Done until that Turn is seen", () => {
    const done = {
      focused: false,
      status: "complete" as const,
      finishedAt: 200,
    };
    expect(sessionRailUnreadVisible({ ...done, readThrough: undefined })).toBe(
      true,
    );
    expect(sessionRailUnreadVisible({ ...done, readThrough: 200 })).toBe(false);
    expect(sessionRailUnreadVisible({ ...done, readThrough: 100 })).toBe(true);
  });
});

describe("sessionRailGitLabel", () => {
  it("shows a named branch and hides detached HEAD", () => {
    expect(sessionRailGitLabel("abcdefghij0123456789ABCDEF")).toBe(
      "abcdefghij0123456789ABC…",
    );
    expect(sessionRailGitLabel("main")).toBe("main");
    expect(sessionRailGitLabel("main (detached)")).toBe("");
    expect(sessionRailGitLabel(null)).toBe("");
  });
});
