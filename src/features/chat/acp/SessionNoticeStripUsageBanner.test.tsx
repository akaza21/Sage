import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { ComponentProps } from "react";

import type { AcpChatPage } from "../../../domain/acpProjection";
import { safeSessionNotices } from "../../../services/acpSessionNotices";
import { ChatComposerRegion } from "../ChatComposerRegion";
import { SessionNoticeStrip } from "./SessionNoticeStrip";
import { UsageLimitBanner } from "./SessionNoticeStripUsageBanner";
import { composerProblem } from "../ComposerStatusNotices";
import { settleLazyModules } from "../../../test/settleLazyModules";

afterEach(cleanup);

// The session notices as the native projection serializes them.
const inAnHour = () => Math.floor(Date.now() / 1_000) + 3_600;
const wire = (level: string, usedPercent: number, resetsAt = inAnHour()) => [
  {
    identity: "usage-limit:seven_day",
    level,
    diagnostic: false,
    text: "You're close to your Claude weekly limit (85% used).",
    source: "claude code",
    usageLimit: {
      provider: "Claude",
      usedPercent,
      windowMinutes: 10_080,
      resetsAt,
    },
  },
  {
    identity: "access-mode-guard",
    level: "warning",
    text: "Access mode restricted.",
    source: "runtime",
  },
];

const pageWith = (notices: unknown[]) =>
  ({
    chatId: "chat-a",
    currentSessionId: "session-a",
    sessionNotices: safeSessionNotices(notices),
  }) as unknown as AcpChatPage;

const weekly = /^85% of your weekly Claude limit used · resets /;

it("shows the limit above the composer field and not in the transcript strip", async () => {
  const page = pageWith(wire("warning", 85));
  render(
    <ChatComposerRegion
      {...(composerProps as ComponentProps<typeof ChatComposerRegion>)}
      chatAuth={{ page, errorKind: null }}
    />,
  );
  const banner = (await screen.findByText(weekly)).closest("li")!;
  expect(banner).toHaveAttribute("role", "status");
  const field = screen.getByRole("combobox", { name: "Message agent" });
  expect(banner.closest("form")).toBe(field.closest("form"));
  expect(
    banner.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();

  cleanup();
  render(<SessionNoticeStrip session="s" notices={page.sessionNotices!} />);
  const strip = screen.getByRole("region", { name: "Session notices" });
  expect(within(strip).getByText("Access mode restricted.")).toBeVisible();
  expect(within(strip).queryByText(/Claude weekly limit/)).toBeNull();
});

it("leads the composer's one ordered notice stack and stays dismissed through a sign-in refusal", async () => {
  const page = { ...pageWith(wire("warning", 85)), turns: [] };
  const props = {
    ...(composerProps as ComponentProps<typeof ChatComposerRegion>),
    chatAuth: { page, errorKind: null },
    disabledReason: "Choose a model to send.",
    workbenchError: composerProblem(
      "workspace",
      "project-a",
      "Workspace could not be refreshed.",
    ),
  };
  const { rerender } = render(<ChatComposerRegion {...props} />);
  const banner = (await screen.findByText(weekly)).closest("li")!;
  const stack = screen.getByRole("region", { name: "Composer notices" });
  const field = screen.getByRole("combobox", { name: "Message agent" });
  const follows = (a: Element, b: Element) =>
    !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
  // The visible reason comes first in source order; the error still leads.
  expect([...stack.children].map((child) => child.textContent)).toEqual([
    "Error: Workspace could not be refreshed.",
    "Choose a model to send.",
  ]);
  expect(within(stack).getByRole("alert")).toBe(stack.children[0]);
  expect(follows(banner, stack) && follows(stack, field)).toBe(true);

  fireEvent.click(screen.getByRole("button", { name: /^Dismiss: 85% of/ }));
  rerender(
    <ChatComposerRegion
      {...props}
      chatAuth={{ page, errorKind: "signInRequired" }}
      chatError={composerProblem(
        "signInRequired",
        "chat-a",
        "The harness requires sign-in.",
      )}
    />,
  );
  await settleLazyModules();
  expect(screen.getByText("The harness requires sign-in.")).toBeVisible();
  expect(screen.queryByText(weekly)).toBeNull();
});

it("stays dismissed until the window's level changes, and a reached limit is an alert", () => {
  const { rerender } = render(
    <UsageLimitBanner page={pageWith(wire("warning", 85))} />,
  );
  fireEvent.click(screen.getByRole("button", { name: /^Dismiss: 85% of/ }));
  expect(screen.queryByRole("status")).toBeNull();
  rerender(<UsageLimitBanner page={pageWith(wire("warning", 92))} />);
  expect(screen.queryByRole("status")).toBeNull();
  rerender(<UsageLimitBanner page={pageWith(wire("error", 100))} />);
  expect(screen.getByRole("alert")).toHaveTextContent(
    /^You've reached your weekly Claude limit · resets /,
  );
  rerender(<UsageLimitBanner page={pageWith(wire("info", 3))} />);
  expect(screen.queryByRole("list", { name: "Usage limits" })).toBeNull();
});

it("hides a limit whose window has already reset", () => {
  const passed = Math.floor(Date.now() / 1_000) - 60;
  render(<UsageLimitBanner page={pageWith(wire("error", 100, passed))} />);
  expect(screen.queryByRole("list", { name: "Usage limits" })).toBeNull();
});

it("suppresses usage banners below 80% unless reached and opens MCP pill popover", async () => {
  render(
    <UsageLimitBanner
      page={pageWith([
        {
          identity: "usage-limit:seven_day",
          level: "warning",
          text: "55% used",
          usageLimit: {
            provider: "Claude",
            usedPercent: 55,
            windowMinutes: 10_080,
            resetsAt: inAnHour(),
          },
        },
        {
          identity: "mcp-init:linear-auth",
          level: "warning",
          diagnostic: true,
          text: "The MCP server linear needs sign-in before its tools can be used.",
          source: "claude code",
        },
        {
          identity: "mcp-init:broken",
          level: "warning",
          diagnostic: true,
          text: "The MCP server broken failed to connect; its tools are unavailable.",
          source: "claude code",
        },
      ])}
    />,
  );
  expect(screen.queryByRole("list", { name: "Usage limits" })).toBeNull();
  const pill = screen.getByRole("button", { name: /MCP server issues \(1\)/ });
  expect(pill).toHaveTextContent("MCP · 1");
  fireEvent.click(pill);
  await settleLazyModules();
  expect(
    await screen.findByRole("dialog", { name: "MCP server status" }),
  ).toHaveTextContent("The MCP server broken failed to connect");
});

const composerProps = {
  composerRef: { current: null },
  fieldId: "message",
  dictationScope: "chat-a",
  descriptionId: "description",
  disabledReasonId: "disabled-reason",
  text: "",
  attachedContext: [],
  enabled: true,
  actionBusy: false,
  activeTurn: false,
  projectTransitioning: false,
  workbenchError: null,
  chatError: null,
  availableBinding: true,
  canPrompt: true,
  discoveryPhase: "ready",
  sessionHarnessId: null,
  sessionModelId: null,
  selectedHarnessId: null,
  selectedModelId: null,
  sessionPromptUnavailable: false,
  sessionConfig: null,
  modePending: false,
  modeError: null,
  focused: true,
  onSetSessionMode: vi.fn(),
  onSetSessionConfigOption: vi.fn(),
  onSelectHarness: vi.fn(),
  onSelectModel: vi.fn(),
  missingBindingNotice: false,
  disabledReason: null,
  project: { name: "Project" },
  usage: null,
  onSubmit: vi.fn(),
  onTextChange: vi.fn(),
  onRemoveContext: vi.fn(),
  onCancelTurn: null,
};
