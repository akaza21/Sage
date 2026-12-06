import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ResourceHistoryResponse,
  ResourceSnapshot,
} from "./resourceTelemetryModel";
import { SettingsResourcesPage } from "./SettingsResourcesPage";

const SNAPSHOT: ResourceSnapshot = {
  sampledAtMs: Date.now(),
  samplingIntervalMs: 2000,
  active: true,
  ioSemantics: "all-io",
  collectionDurationMicros: 3200,
  scannedProcessCount: 180,
  retainedProcessCount: 4,
  all: {
    processCount: 4,
    currentCpuPercent: 18.4,
    observedCpuTimeMs: 42_000,
    currentRssBytes: 420 * 1024 * 1024,
    peakRssBytes: 460 * 1024 * 1024,
    ioReadBytesPerSecond: 128 * 1024,
    ioWriteBytesPerSecond: 32 * 1024,
    ioReadBytesTotal: 16 * 1024 * 1024,
    ioWriteBytesTotal: 4 * 1024 * 1024,
    processStarts: 2,
    processExits: 1,
  },
  appAndAgents: {
    processCount: 3,
    currentCpuPercent: 14.2,
    observedCpuTimeMs: 31_000,
    currentRssBytes: 240 * 1024 * 1024,
    peakRssBytes: 260 * 1024 * 1024,
    ioReadBytesPerSecond: 100 * 1024,
    ioWriteBytesPerSecond: 24 * 1024,
    ioReadBytesTotal: 12 * 1024 * 1024,
    ioWriteBytesTotal: 3 * 1024 * 1024,
    processStarts: 2,
    processExits: 1,
  },
  harnesses: {
    processCount: 2,
    currentCpuPercent: 11.5,
    observedCpuTimeMs: 22_000,
    currentRssBytes: 170 * 1024 * 1024,
    peakRssBytes: 190 * 1024 * 1024,
    ioReadBytesPerSecond: 80 * 1024,
    ioWriteBytesPerSecond: 20 * 1024,
    ioReadBytesTotal: 10 * 1024 * 1024,
    ioWriteBytesTotal: 2 * 1024 * 1024,
    processStarts: 1,
    processExits: 0,
  },
  webview: {
    processCount: 1,
    currentCpuPercent: 4.2,
    observedCpuTimeMs: 11_000,
    currentRssBytes: 180 * 1024 * 1024,
    peakRssBytes: 200 * 1024 * 1024,
    ioReadBytesPerSecond: 28 * 1024,
    ioWriteBytesPerSecond: 8 * 1024,
    ioReadBytesTotal: 4 * 1024 * 1024,
    ioWriteBytesTotal: 1 * 1024 * 1024,
    processStarts: 0,
    processExits: 0,
  },
  processes: [
    {
      identityKey: "100:1",
      pid: 100,
      parentPid: null,
      depth: 0,
      startTimeMs: 1,
      name: "sage.exe",
      command: "sage.exe",
      category: "app",
      harnessGroup: null,
      cpuPercent: 2.7,
      cpuTimeMs: 9000,
      rssBytes: 70 * 1024 * 1024,
      ioReadBytesPerSecond: 20 * 1024,
      ioWriteBytesPerSecond: 4 * 1024,
      ioReadBytesTotal: 2 * 1024 * 1024,
      ioWriteBytesTotal: 1024 * 1024,
    },
    {
      identityKey: "200:2",
      pid: 200,
      parentPid: 100,
      depth: 1,
      startTimeMs: 2,
      name: "node.exe",
      command: "node /cli/claude.js",
      category: "harness",
      harnessGroup: "claude",
      cpuPercent: 9.5,
      cpuTimeMs: 18_000,
      rssBytes: 140 * 1024 * 1024,
      ioReadBytesPerSecond: 60 * 1024,
      ioWriteBytesPerSecond: 16 * 1024,
      ioReadBytesTotal: 8 * 1024 * 1024,
      ioWriteBytesTotal: 1500 * 1024,
    },
    {
      identityKey: "201:3",
      pid: 201,
      parentPid: 200,
      depth: 2,
      startTimeMs: 3,
      name: "git.exe",
      command: "git status",
      category: "app-child",
      harnessGroup: "claude",
      cpuPercent: 2.0,
      cpuTimeMs: 4000,
      rssBytes: 30 * 1024 * 1024,
      ioReadBytesPerSecond: 20 * 1024,
      ioWriteBytesPerSecond: 4 * 1024,
      ioReadBytesTotal: 2 * 1024 * 1024,
      ioWriteBytesTotal: 500 * 1024,
    },
    {
      identityKey: "300:4",
      pid: 300,
      parentPid: 100,
      depth: 1,
      startTimeMs: 4,
      name: "msedgewebview2.exe",
      command: "msedgewebview2.exe --type=renderer",
      category: "webview-renderer",
      harnessGroup: null,
      cpuPercent: 4.2,
      cpuTimeMs: 11_000,
      rssBytes: 180 * 1024 * 1024,
      ioReadBytesPerSecond: 28 * 1024,
      ioWriteBytesPerSecond: 8 * 1024,
      ioReadBytesTotal: 4 * 1024 * 1024,
      ioWriteBytesTotal: 1024 * 1024,
    },
  ],
};

const HISTORY: ResourceHistoryResponse = {
  windowMs: 900_000,
  bucketMs: 30_000,
  buckets: [
    {
      bucketStartMs: 1_000_000,
      bucketEndMs: 1_030_000,
      sampleCount: 4,
      avgCpuPercent: 18.4,
      maxCpuPercent: 24.0,
      avgRssBytes: 420 * 1024 * 1024,
      maxRssBytes: 460 * 1024 * 1024,
      ioReadBytes: 256 * 1024,
      ioWriteBytes: 64 * 1024,
    },
  ],
  topProcesses: [
    {
      identityKey: "200:2",
      pid: 200,
      name: "node.exe",
      category: "harness",
      harnessGroup: "claude",
      avgCpuPercent: 9.5,
      peakRssBytes: 140 * 1024 * 1024,
      ioReadBytes: 128 * 1024,
      ioWriteBytes: 32 * 1024,
    },
  ],
};

const invoke = vi.hoisted(() =>
  vi.fn(async (command: string, args?: unknown): Promise<unknown> => {
    if (command === "set_resource_monitor_active") return null;
    if (command === "get_resource_telemetry_snapshot") return SNAPSHOT;
    if (command === "get_resource_telemetry_history") {
      const windowMs = (args as { windowMs?: number } | undefined)?.windowMs;
      return { ...HISTORY, windowMs: windowMs ?? HISTORY.windowMs };
    }
    throw new Error(`unexpected command: ${command}`);
  }),
);
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

Object.assign(window, { __TAURI_INTERNALS__: {} });

afterEach(() => {
  invoke.mockClear();
});

describe("SettingsResourcesPage", () => {
  it("activates monitor, renders footprint/harnesses/tree, supports collapse and window switch, and deactivates on unmount", async () => {
    const view = render(<SettingsResourcesPage />);

    expect(await screen.findByText("18.4%")).toBeVisible();
    expect(screen.getByText("420 MB")).toBeVisible();
    expect(screen.getByText("Harnesses")).toBeVisible();
    expect(screen.getAllByText("Harness · claude").length).toBeGreaterThan(0);
    expect(screen.getByText("git.exe")).toBeVisible();
    expect(invoke).toHaveBeenCalledWith("set_resource_monitor_active", {
      active: true,
    });

    fireEvent.click(screen.getByRole("button", { name: "Collapse node.exe" }));
    expect(screen.queryByText("git.exe")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Expand node.exe" }));
    expect(screen.getByText("git.exe")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "1h" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("get_resource_telemetry_history", {
        windowMs: 3_600_000,
      }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() =>
      expect(
        invoke.mock.calls.filter(
          ([cmd]) => cmd === "get_resource_telemetry_snapshot",
        ).length,
      ).toBeGreaterThanOrEqual(2),
    );

    view.unmount();
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("set_resource_monitor_active", {
        active: false,
      }),
    );
  });

  it("shows a desktop-only notice outside Tauri runtime without calling IPC", () => {
    const internals = (window as { __TAURI_INTERNALS__?: unknown })
      .__TAURI_INTERNALS__;
    delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    try {
      render(<SettingsResourcesPage />);
      expect(
        screen.getByText(
          "Live resource monitoring is available in the desktop app.",
        ),
      ).toBeVisible();
      expect(invoke).not.toHaveBeenCalled();
    } finally {
      Object.assign(window, { __TAURI_INTERNALS__: internals });
    }
  });
});
