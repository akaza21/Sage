import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ProjectRepositoryStatus } from "../domain/repository";
import { ResourceStateNotice } from "../ui/ResourceStateNotice";
import {
  installPerfDiagnosticsShortcut,
  resetPerfDiagnosticsForTest,
  togglePerfDiagnosticsOverlay,
} from "./perfDiagnostics";
import type { PerfDiagnosticsSnapshot } from "./perfDiagnosticsStore";
import { shareRepositoryStatus } from "../shared/state/shareRepositoryStatus";

const readSnapshot = () =>
  (
    window as unknown as {
      __sagePerfDiagnostics: () => PerfDiagnosticsSnapshot;
    }
  ).__sagePerfDiagnostics();

function repoStatus(elapsedMs: number): ProjectRepositoryStatus {
  return {
    truncated: false,
    elapsedMs,
    roots: [
      {
        rootId: "root-a",
        state: "repository",
        branch: "main",
        changes: [],
        truncated: false,
        elapsedMs,
        message: null,
      },
    ],
  };
}

describe("perfDiagnostics overlay (Guardrail 4)", () => {
  afterEach(async () => {
    await togglePerfDiagnosticsOverlay(false);
    resetPerfDiagnosticsForTest();
  });

  it("records Rust elapsed_ms even on unchanged shareRepositoryStatus refreshes and toggles via shortcut", async () => {
    const first = repoStatus(42);
    const second = repoStatus(18);
    expect(shareRepositoryStatus(first, second)).toBe(first);

    const uninstall = installPerfDiagnosticsShortcut();
    try {
      const snapshot = readSnapshot();
      expect(snapshot.gitStatusCount).toBe(1);
      expect(snapshot.gitStatusLatestMs).toBe(18);
      expect(snapshot.gitStatusP50Ms).toBe(18);

      expect(
        screen.queryByRole("region", { name: "Performance diagnostics" }),
      ).toBeNull();
      await act(async () => {
        fireEvent.keyDown(window, {
          key: "D",
          ctrlKey: true,
          shiftKey: true,
          altKey: true,
        });
      });
      const region = await screen.findByRole("region", {
        name: "Performance diagnostics",
      });
      expect(region).toHaveTextContent("18 ms");
      expect(region).toHaveTextContent("Long tasks");

      await act(async () => {
        fireEvent.click(
          screen.getByRole("button", { name: "Close performance diagnostics" }),
        );
      });
      expect(
        screen.queryByRole("region", { name: "Performance diagnostics" }),
      ).toBeNull();
    } finally {
      uninstall();
    }
  });

  it("captures ResourceStateNotice loading visibility in perf diagnostics and overlay", async () => {
    const uninstall = installPerfDiagnosticsShortcut();
    try {
      const { unmount } = render(
        <ResourceStateNotice state="loading" title="Loading diff…" />,
      );
      unmount();

      const snapshot = readSnapshot();
      expect(snapshot.loadingTraceCount).toBe(1);
      expect(snapshot.loadingTraceSamples[0]).toMatchObject({
        surface: "Loading diff…",
        trigger: "resource-loading",
      });
      await act(async () => {
        await togglePerfDiagnosticsOverlay(true);
      });
      const region = await screen.findByRole("region", {
        name: "Performance diagnostics",
      });
      expect(region).toHaveTextContent("Loading states: 1");
      expect(region).toHaveTextContent("Loading diff…");
    } finally {
      uninstall();
    }
  });
});
