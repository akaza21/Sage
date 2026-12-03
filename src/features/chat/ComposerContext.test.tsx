import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AcpUsageRequest } from "../../domain/acpUsage";
import { acpUsageDesktop } from "../../services/acpUsageDesktop";
import type { ChatUsage } from "./acp/chatUsage";
import { ComposerContext } from "./ComposerContext";
import { UsageReport } from "./ComposerUsageLimits";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function usage(totalTokens: number, contextWindow?: number): ChatUsage {
  return {
    inputTokens: totalTokens,
    outputTokens: 0,
    totalTokens,
    ...(contextWindow === undefined ? {} : { contextWindow }),
  };
}

describe("ComposerContext", () => {
  it("hides context when capacity is unknown", () => {
    render(<ComposerContext usage={usage(6_000)} />);
    expect(screen.queryByLabelText("Composer context")).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("renders reported usage against a known runtime context window", async () => {
    render(<ComposerContext usage={usage(6_000, 272_000)} />);
    await screen.findByRole("progressbar");

    expect(screen.getByLabelText("Composer context")).toHaveTextContent(
      "6K context",
    );
    expect(
      document.querySelector(".composer__context-usage-label"),
    ).toHaveTextContent("6K context");
    const meter = screen.getByRole("progressbar", {
      name: `${(6_000).toLocaleString()} used / ${(272_000).toLocaleString()} total tokens`,
    });
    expect(meter).toHaveAttribute("aria-valuemin", "0");
    expect(meter).toHaveAttribute("aria-valuemax", "272000");
    expect(meter).toHaveAttribute("aria-valuenow", "6000");
    expect(meter).toHaveAttribute(
      "aria-valuetext",
      `${(6_000).toLocaleString()} / ${(272_000).toLocaleString()} tokens used`,
    );
    expect(meter).toHaveAttribute("data-tooltip", "6k / 272k tokens · 2%");
    expect(meter).not.toHaveAttribute("title");
    expect(meter).toHaveAttribute("tabindex", "0");
    expect(meter).toHaveAttribute(
      "aria-label",
      `${(6_000).toLocaleString()} used / ${(272_000).toLocaleString()} total tokens`,
    );
    expect(meter).not.toHaveTextContent("%");
  });

  it("shows a chat's real context use in the usage popover even past its window", async () => {
    vi.spyOn(acpUsageDesktop, "read").mockResolvedValue({ kind: "offline" });
    render(
      <ComposerContext
        usage={usage(300_000, 272_000)}
        usageRequest={
          {
            projectId: "project-a",
            projectGeneration: "1",
            chatId: "chat-a",
            sessionId: "session-a",
            runtimeEpoch: "2",
          } as AcpUsageRequest
        }
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Show usage/ }));
    const dialog = await screen.findByRole("dialog", { name: "Usage" });
    expect(dialog).toHaveTextContent("Context window0% left");
    const compact = new Intl.NumberFormat(undefined, {
      notation: "compact",
      maximumFractionDigits: 1,
    });
    expect(dialog).toHaveTextContent(
      `${compact.format(300_000)} / ${compact.format(272_000)} tokens used`,
    );
    vi.restoreAllMocks();
  });

  it("keeps usage reachable from an empty ring while the context count is unknown", async () => {
    vi.spyOn(acpUsageDesktop, "read").mockResolvedValue({ kind: "offline" });
    render(
      <ComposerContext
        usage={null}
        usageRequest={
          {
            projectId: "project-a",
            projectGeneration: "1",
            chatId: "chat-a",
            sessionId: "session-a",
            runtimeEpoch: "2",
          } as AcpUsageRequest
        }
      />,
    );
    const trigger = await screen.findByRole("button", {
      name: "Context unknown. Show usage",
    });
    expect(trigger).toHaveAttribute("data-tooltip", "Context unknown · Usage");
    expect(trigger).not.toHaveAttribute("title");
    expect(trigger.style.getPropertyValue("--composer-context-usage")).toBe(
      "0%",
    );
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "Usage" });
    expect(dialog).not.toHaveTextContent("Context window");
    vi.restoreAllMocks();
  });

  it("clamps only the visual and numeric progressbar value when usage is over capacity", async () => {
    render(<ComposerContext usage={usage(300_000, 272_000)} />);
    await screen.findByRole("progressbar");

    expect(screen.getByLabelText("Composer context")).toHaveTextContent(
      "300K context",
    );
    expect(
      document.querySelector(".composer__context-usage-label"),
    ).toHaveTextContent("300K context");
    const meter = screen.getByRole("progressbar", {
      name: `${(300_000).toLocaleString()} used / ${(272_000).toLocaleString()} total tokens`,
    });
    expect(meter).toHaveAttribute("aria-valuenow", "272000");
    expect(meter).toHaveAttribute(
      "aria-valuetext",
      `${(300_000).toLocaleString()} / ${(272_000).toLocaleString()} tokens used`,
    );
    expect(meter).toHaveAttribute("data-tooltip", "300k / 272k tokens · 110%");
    expect(meter).not.toHaveAttribute("title");
    expect(meter).toHaveStyle({ "--composer-context-usage": "100%" });
  });

  it("does not render a meter for invalid in-memory capacity", () => {
    render(<ComposerContext usage={usage(6_000, 0)} />);

    expect(screen.queryByLabelText("Composer context")).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("does not render usage or a meter without a reported total", () => {
    const { rerender } = render(<ComposerContext usage={null} />);

    expect(screen.queryByText(/Reported usage/)).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();

    rerender(<ComposerContext usage={null} />);
    expect(screen.queryByText(/Reported usage/)).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("reads usage limits only when opened and drops them when closed", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.UTC(2026, 10, 12, 9));
    const read = vi.spyOn(acpUsageDesktop, "read").mockResolvedValue({
      kind: "usage",
      snapshot: {
        plan: "Pro",
        limitReached: true,
        windows: [
          {
            label: null,
            usedPercent: 42,
            windowMinutes: 300,
            resetsAt: null,
          },
          {
            label: "Opus",
            usedPercent: 55,
            windowMinutes: 10_080,
            resetsAt: Date.UTC(2026, 10, 18, 3, 37) / 1_000,
          },
        ],
        session: null,
      },
    });
    const request = {
      projectId: "project-a",
      projectGeneration: "1",
      chatId: "chat-a",
      sessionId: "session-a",
      runtimeEpoch: "2",
    } as AcpUsageRequest;
    render(
      <ComposerContext usage={usage(6_000, 272_000)} usageRequest={request} />,
    );
    const trigger = await screen.findByRole("button", {
      name: /Show usage/,
    });
    expect(read).not.toHaveBeenCalled();

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "Usage" });
    expect(dialog.firstElementChild).toHaveTextContent(
      "Context window98% left",
    );
    const compact = new Intl.NumberFormat(undefined, {
      notation: "compact",
      maximumFractionDigits: 1,
    });
    expect(dialog).toHaveTextContent(
      `${compact.format(6_000)} / ${compact.format(272_000)} tokens used`,
    );
    expect(read).toHaveBeenCalledWith(request);
    // Provider usage limits now live in the left rail popover, not the composer.
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);

    fireEvent.click(trigger);
    expect(screen.queryByRole("dialog", { name: "Usage" })).toBeNull();

    render(<UsageReport request={request} includeLimits />);
    const limits = await screen.findAllByRole("listitem");
    expect(limits.map((limit) => limit.textContent)).toEqual([
      "5-hour limit58% left",
      `Opus weekly limit45% leftResets ${new Date(
        Date.UTC(2026, 10, 18, 3, 37),
      ).toLocaleString(undefined, {
        weekday: "short",
        hour: "numeric",
        minute: "2-digit",
      })}`,
    ]);
    expect(screen.getByRole("alert")).toHaveTextContent("Usage limit reached.");
    expect(screen.getByText("Pro plan")).toBeVisible();
    read.mockRestore();
  });

  it("shows a session's tokens and cost when its harness reports no limits", async () => {
    const read = vi.spyOn(acpUsageDesktop, "read").mockResolvedValue({
      kind: "usage",
      snapshot: {
        plan: null,
        limitReached: false,
        windows: [],
        session: {
          inputTokens: 50_000,
          outputTokens: 10_000,
          cacheReadTokens: 40_000,
          cacheWriteTokens: 0,
          totalTokens: 100_000,
          costUsd: 0.0125,
        },
      },
    });
    render(
      <ComposerContext
        usage={usage(6_000, 272_000)}
        usageRequest={
          {
            projectId: "project-a",
            projectGeneration: "1",
            chatId: "chat-a",
            sessionId: "session-a",
            runtimeEpoch: "2",
          } as AcpUsageRequest
        }
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Show usage/ }));
    const rows = await screen.findByLabelText("This session");
    const pairs = [...rows.querySelectorAll("div")].map((row) => [
      row.querySelector("dt")?.textContent,
      row.querySelector("dd")?.textContent,
    ]);
    expect(pairs).toEqual([
      ["Input", (50_000).toLocaleString()],
      ["Output", (10_000).toLocaleString()],
      ["Cache read", (40_000).toLocaleString()],
      ["Total tokens", (100_000).toLocaleString()],
      ["Cost", expect.stringMatching(/0[.,]0125/)],
    ]);
    expect(screen.getByText("This session")).toBeVisible();
    expect(screen.queryByRole("progressbar", { name: /used$/ })).toBeNull();
    read.mockRestore();
  });
});
