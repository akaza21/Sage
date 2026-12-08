import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ProjectRepositoryStatus } from "../domain/repository";
import {
  installPerfDiagnosticsShortcut,
  resetPerfDiagnosticsForTest,
  togglePerfDiagnosticsOverlay,
} from "./perfDiagnostics";
import type { PerfDiagnosticsSnapshot } from "./perfDiagnosticsStore";
import { shareRepositoryStatus } from "../shared/state/shareRepositoryStatus";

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
      const readSnapshot = (
        window as Window & {
          __sagePerfDiagnostics?: () => PerfDiagnosticsSnapshot;
        }
      ).__sagePerfDiagnostics;
      const snapshot = readSnapshot!();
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
});
