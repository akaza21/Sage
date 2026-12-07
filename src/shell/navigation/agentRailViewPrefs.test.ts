import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import {
  agentRailViewPrefs,
  resetAgentRailViewPrefs,
  restoreAgentRailViewPrefs,
  setAgentRailOrdering,
  setAgentRailOrganize,
  setAgentRailPref,
  useAgentRailViewPrefs,
} from "./agentRailViewPrefs";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../test/__tests__/tauri";

type StoredView = {
  organize: string;
  ordering: string;
  showSubtitle?: boolean;
  showTimestamps?: boolean;
  showStatusBadges?: boolean;
  autoPin?: boolean;
};

const settings = vi.hoisted(() => ({
  stored: null as null | StoredView,
  refuseWrites: false,
  slowRead: null as null | Promise<void>,
  refuseReads: false,
}));
vi.mock("../../ports/nativeInvoke", async (importOriginal) => ({
  ...((await importOriginal()) as object),
  invokeNative: async (command: string, args?: { view: StoredView }) => {
    if (command === "agent_rail_view") {
      const stored = settings.stored ?? {
        organize: "project",
        ordering: "recency",
      };
      if (settings.slowRead) await settings.slowRead;
      if (settings.refuseReads) throw new Error("database locked");
      return stored;
    }
    if (command === "agent_rail_set_view") {
      if (settings.refuseWrites) throw new Error("disk full");
      if (!args) throw new Error("missing view");
      settings.stored = { ...args.view };
      return settings.stored;
    }
    throw new Error(`unexpected command ${command}`);
  },
}));

beforeEach(() => {
  installTauriInternals();
  settings.stored = null;
  settings.refuseWrites = false;
  settings.slowRead = null;
  settings.refuseReads = false;
  resetAgentRailViewPrefs();
});

afterEach(() => {
  clearTauriInternals();
  resetAgentRailViewPrefs();
});

it("restores the stored layout when the rail first reads it", async () => {
  settings.stored = { organize: "list", ordering: "manual" };
  const { result } = renderHook(() => useAgentRailViewPrefs());
  await waitFor(() =>
    expect(result.current).toMatchObject({
      organize: "list",
      ordering: "manual",
    }),
  );
});

it("stores each choice natively so a later launch gets it back", async () => {
  await restoreAgentRailViewPrefs();
  setAgentRailOrganize("status");
  setAgentRailOrdering("manual");
  setAgentRailPref("showSubtitle", true);
  setAgentRailPref("showTimestamps", false);
  setAgentRailPref("showStatusBadges", false);
  setAgentRailPref("autoPin", true);
  await waitFor(() =>
    expect(settings.stored).toEqual({
      organize: "status",
      ordering: "manual",
      showSubtitle: true,
      showTimestamps: false,
      showStatusBadges: false,
      autoPin: true,
    }),
  );

  resetAgentRailViewPrefs();
  expect(agentRailViewPrefs().organize).toBe("project");
  await restoreAgentRailViewPrefs();
  expect(agentRailViewPrefs()).toMatchObject({
    organize: "status",
    ordering: "manual",
    showSubtitle: true,
    showTimestamps: false,
    showStatusBadges: false,
    autoPin: true,
  });
});

it("returns to the stored layout when a write is refused", async () => {
  settings.stored = { organize: "project", ordering: "manual" };
  await restoreAgentRailViewPrefs();
  settings.refuseWrites = true;
  act(() => setAgentRailOrganize("list"));
  expect(agentRailViewPrefs().organize).toBe("list");
  await waitFor(() => expect(agentRailViewPrefs().organize).toBe("project"));
  expect(agentRailViewPrefs().ordering).toBe("manual");
});

it("ignores stored values the rail does not know", async () => {
  settings.stored = { organize: "unknown", ordering: "title" };
  await restoreAgentRailViewPrefs();
  expect(agentRailViewPrefs()).toMatchObject({
    organize: "project",
    ordering: "recency",
  });
});

it("keeps a choice made while the stored layout is still loading", async () => {
  settings.stored = { organize: "project", ordering: "manual" };
  let release = () => {};
  settings.slowRead = new Promise((resolve) => {
    release = resolve;
  });
  const loading = restoreAgentRailViewPrefs();
  act(() => setAgentRailOrganize("list"));
  expect(agentRailViewPrefs().organize).toBe("list");

  release();
  await act(() => loading);
  expect(agentRailViewPrefs()).toMatchObject({
    organize: "list",
    ordering: "manual",
  });
  await waitFor(() =>
    expect(settings.stored).toMatchObject({
      organize: "list",
      ordering: "manual",
    }),
  );
});

it("stores a choice made during a load that then fails", async () => {
  settings.stored = { organize: "project", ordering: "manual" };
  settings.refuseReads = true;
  let release = () => {};
  settings.slowRead = new Promise((resolve) => {
    release = resolve;
  });
  const loading = restoreAgentRailViewPrefs();
  act(() => setAgentRailOrganize("list"));
  release();
  await act(() => loading);
  expect(agentRailViewPrefs().organize).toBe("list");
  await waitFor(() =>
    expect(settings.stored).toMatchObject({
      organize: "list",
      ordering: "recency",
    }),
  );
});

it("tries the read again after a failure with no pending choice", async () => {
  settings.stored = { organize: "list", ordering: "manual" };
  settings.refuseReads = true;
  await restoreAgentRailViewPrefs();
  expect(agentRailViewPrefs().organize).toBe("project");
  settings.refuseReads = false;
  await restoreAgentRailViewPrefs();
  expect(agentRailViewPrefs()).toMatchObject({
    organize: "list",
    ordering: "manual",
  });
});

it("loads the stored layout once storage recovers from a failed read and save", async () => {
  settings.stored = { organize: "project", ordering: "manual" };
  settings.refuseReads = true;
  settings.refuseWrites = true;
  let release = () => {};
  settings.slowRead = new Promise((resolve) => {
    release = resolve;
  });
  const loading = restoreAgentRailViewPrefs();
  act(() => setAgentRailOrganize("list"));
  release();
  await act(() => loading);
  await waitFor(() => expect(agentRailViewPrefs().organize).toBe("project"));

  settings.refuseReads = false;
  settings.refuseWrites = false;
  settings.slowRead = null;
  await restoreAgentRailViewPrefs();
  expect(agentRailViewPrefs()).toMatchObject({
    organize: "project",
    ordering: "manual",
  });
});
