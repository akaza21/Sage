import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import type { HarnessDefinition } from "../../domain/harness";
import HarnessConfigDrawer from "./HarnessConfigDrawer";

const ipcMock = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeInvokeMock(),
);

vi.mock("../../ports/nativeInvoke", () => ({
  invokeNative: ipcMock.invokeNative,
  isTauriRuntime: ipcMock.isTauriRuntime,
}));

const baseHarness: HarnessDefinition = harness({
  id: "claude-code",
  name: "Claude Code",
  description: "Anthropic CLI agent",
  bindingId: "claude-code-sdk",
  accessModes: [],
  version: "2.1.10",
  resolvedPath: "C:\\tools\\claude.exe",
  binarySource: "path",
  configDirEnvVar: "CLAUDE_CONFIG_DIR",
});

beforeEach(() => {
  ipcMock.invokeNative.mockReset();
});

it("verifies binary override path and renders live version or error feedback", async () => {
  ipcMock.invokeNative
    .mockResolvedValueOnce({
      valid: true,
      resolvedPath: "C:\\custom\\claude.exe",
      version: "2.1.15",
    })
    .mockResolvedValueOnce({
      valid: false,
      error: "Binary override file does not exist.",
    });

  render(
    <HarnessConfigDrawer
      harness={baseHarness}
      selected={false}
      available={true}
      showSignInHint={false}
      disabled={false}
      onOverridesChange={vi.fn()}
    />,
  );

  const input = screen.getByLabelText("Binary path override");
  fireEvent.change(input, { target: { value: "C:\\custom\\claude.exe" } });
  fireEvent.click(screen.getByRole("button", { name: "Verify" }));

  expect(await screen.findByText(/Valid · v2\.1\.15/)).toBeVisible();
  expect(ipcMock.invokeNative).toHaveBeenCalledWith(
    "validate_harness_binary_path",
    { harnessId: "claude-code", binaryPath: "C:\\custom\\claude.exe" },
  );

  fireEvent.change(input, { target: { value: "C:\\missing\\claude.exe" } });
  expect(screen.queryByText(/Valid/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Verify" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Binary override file does not exist.",
  );
});

import { useState } from "react";
import type { HarnessOverride } from "./api/harnessOverrides";
import { harness } from "../../test/__tests__/factories";

function StatefulDrawer({
  harness,
  onOverridesChange,
}: {
  harness: HarnessDefinition;
  onOverridesChange: (next: HarnessOverride[]) => void;
}) {
  const [overrides, setOverrides] = useState<HarnessOverride[]>([]);
  return (
    <HarnessConfigDrawer
      harness={harness}
      override={overrides.find((entry) => entry.harnessId === harness.id)}
      selected={false}
      available={true}
      showSignInHint={false}
      disabled={false}
      onOverridesChange={(next) => {
        setOverrides(next);
        onOverridesChange(next);
      }}
    />
  );
}

it("renders configDir section only when configDirEnvVar exists and saves/resets overrides", async () => {
  const onOverridesChange = vi.fn();
  const saved = [
    {
      harnessId: "claude-code",
      binaryPath: "C:\\custom\\claude.exe",
      configDir: "C:\\profiles\\work",
    },
  ];
  ipcMock.invokeNative
    .mockResolvedValueOnce(saved)
    .mockResolvedValueOnce([
      { harnessId: "claude-code", configDir: "C:\\profiles\\work" },
    ]);

  render(
    <StatefulDrawer
      harness={baseHarness}
      onOverridesChange={onOverridesChange}
    />,
  );

  expect(
    screen.getAllByText("CLAUDE_CONFIG_DIR").length,
  ).toBeGreaterThanOrEqual(1);
  expect(screen.getByText(/without overriding system HOME/)).toBeVisible();

  fireEvent.change(screen.getByLabelText("Binary path override"), {
    target: { value: "C:\\custom\\claude.exe" },
  });
  fireEvent.change(screen.getByLabelText("Config directory"), {
    target: { value: "C:\\profiles\\work" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));

  await waitFor(() =>
    expect(ipcMock.invokeNative).toHaveBeenCalledWith("set_harness_override", {
      harnessId: "claude-code",
      binaryPath: "C:\\custom\\claude.exe",
      configDir: "C:\\profiles\\work",
    }),
  );
  expect(onOverridesChange).toHaveBeenCalledWith(saved);
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Configuration saved.",
  );

  fireEvent.click(screen.getByRole("button", { name: "Reset to auto" }));
  await waitFor(() =>
    expect(ipcMock.invokeNative).toHaveBeenLastCalledWith(
      "set_harness_override",
      {
        harnessId: "claude-code",
        binaryPath: null,
        configDir: "C:\\profiles\\work",
      },
    ),
  );
});

it("hides configDir section when configDirEnvVar is absent", () => {
  render(
    <HarnessConfigDrawer
      harness={{
        ...baseHarness,
        id: "pi",
        name: "Pi",
        configDirEnvVar: undefined,
      }}
      selected={false}
      available={true}
      showSignInHint={false}
      disabled={false}
      onOverridesChange={vi.fn()}
    />,
  );
  expect(screen.queryByLabelText("Config directory")).toBeNull();
});

it("dismisses on Escape from non-text controls without closing while typing in inputs", () => {
  const onClose = vi.fn();
  const parentKeyDown = vi.fn();
  render(
    <div onKeyDown={parentKeyDown}>
      <HarnessConfigDrawer
        harness={baseHarness}
        selected={false}
        available={true}
        showSignInHint={false}
        disabled={false}
        onOverridesChange={vi.fn()}
        onClose={onClose}
      />
    </div>,
  );

  const input = screen.getByLabelText("Binary path override");
  input.focus();
  fireEvent.keyDown(input, { key: "Escape" });
  expect(onClose).not.toHaveBeenCalled();

  const verify = screen.getByRole("button", { name: "Verify" });
  parentKeyDown.mockClear();
  verify.focus();
  fireEvent.keyDown(verify, { key: "Escape" });
  expect(onClose).toHaveBeenCalledOnce();
  expect(parentKeyDown).not.toHaveBeenCalled();
});
