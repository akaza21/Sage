import { describe, expect, it } from "vitest";
import {
  categoryLabel,
  chartBarHeight,
  cpuScaleMax,
  formatBytes,
  formatCpuTime,
  formatDurationMicros,
  formatRelativeAge,
  processHasChildren,
  visibleProcesses,
  type ResourceProcessSample,
} from "./resourceTelemetryModel";

function proc(
  pid: number,
  depth: number,
  category: ResourceProcessSample["category"] = "app-child",
  harnessGroup: string | null = null,
): ResourceProcessSample {
  return {
    identityKey: `${pid}:1000`,
    pid,
    parentPid: depth === 0 ? null : 1,
    depth,
    startTimeMs: 1000,
    name: `p${pid}`,
    command: `p${pid}`,
    category,
    harnessGroup,
    cpuPercent: 1,
    cpuTimeMs: 1000,
    rssBytes: 1024,
    ioReadBytesPerSecond: 0,
    ioWriteBytesPerSecond: 0,
    ioReadBytesTotal: 0,
    ioWriteBytesTotal: 0,
  };
}

describe("resourceTelemetryModel", () => {
  it("formats bytes, cpu time, durations, and relative ages", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(512 * 1024 * 1024)).toBe("512 MB");
    expect(formatCpuTime(4200)).toBe("4.2s");
    expect(formatCpuTime(125_000)).toBe("2m 5s");
    expect(formatDurationMicros(450)).toBe("450 µs");
    expect(formatDurationMicros(3400)).toBe("3.4 ms");
    expect(formatRelativeAge(10_000, 11_000)).toBe("Updated just now");
    expect(formatRelativeAge(10_000, 16_000)).toBe("Updated 6s ago");
  });

  it("labels categories including harness attribution", () => {
    expect(categoryLabel("harness", "claude")).toBe("Harness · claude");
    expect(categoryLabel("app-child", "codex")).toBe("Child · codex");
    expect(categoryLabel("webview-gpu")).toBe("GPU");
    expect(categoryLabel("app")).toBe("Sage");
  });

  it("hides descendants of collapsed tree nodes while keeping siblings", () => {
    const list = [
      proc(1, 0, "app"),
      proc(2, 1, "harness", "claude"),
      proc(3, 2, "app-child", "claude"),
      proc(4, 3, "app-child", "claude"),
      proc(5, 1, "webview-main"),
      proc(6, 2, "webview-renderer"),
    ];
    expect(processHasChildren(list)).toEqual(
      new Set(["1:1000", "2:1000", "3:1000", "5:1000"]),
    );
    expect(
      visibleProcesses(list, new Set(["2:1000"])).map((item) => item.pid),
    ).toEqual([1, 2, 5, 6]);
    expect(
      visibleProcesses(list, new Set(["1:1000"])).map((item) => item.pid),
    ).toEqual([1]);
  });

  it("scales chart bars and CPU ceiling cleanly", () => {
    expect(cpuScaleMax([])).toBe(10);
    expect(
      cpuScaleMax([
        {
          bucketStartMs: 0,
          bucketEndMs: 15_000,
          sampleCount: 1,
          avgCpuPercent: 32,
          maxCpuPercent: 40,
          avgRssBytes: 1,
          maxRssBytes: 1,
          ioReadBytes: 0,
          ioWriteBytes: 0,
        },
      ]),
    ).toBe(50);
    expect(chartBarHeight(0, 100, 3)).toBe(0);
    expect(chartBarHeight(1, 100, 3)).toBe(3);
    expect(chartBarHeight(50, 100, 3)).toBe(50);
  });
});
