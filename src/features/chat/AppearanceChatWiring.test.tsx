import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { useUiAppearanceStore } from "../../app/uiAppearanceStore";
import { DEFAULT_UI_APPEARANCE } from "../../domain/uiAppearance";
import { ChatTranscriptTurnSummary } from "./ChatTranscriptFooter";
import { ComposerContext } from "./ComposerContext";
import { page as fixturePage } from "./acp/acpProjection.fixture";

const initialAppearance = useUiAppearanceStore.getState();

afterEach(() => {
  cleanup();
  useUiAppearanceStore.setState(initialAppearance, true);
});

describe("Appearance chat wiring", () => {
  it("respects Conversation steps Default vs Verbose and preserves manual per-turn overrides", () => {
    const turn = fixturePage("completed").turns[0]!;
    useUiAppearanceStore.setState({
      appearance: { ...DEFAULT_UI_APPEARANCE, conversationSteps: "default" },
      ready: true,
      error: null,
    });

    render(
      <ChatTranscriptTurnSummary turn={turn} hasActivities>
        <p>Step details</p>
      </ChatTranscriptTurnSummary>,
    );

    const toggle = screen.getByRole("button", { name: /Worked/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("Step details")).toBeNull();

    // Switching to Verbose expands untouched settled turns live.
    act(() => {
      useUiAppearanceStore.setState({
        appearance: { ...DEFAULT_UI_APPEARANCE, conversationSteps: "verbose" },
      });
    });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("Step details")).toBeVisible();

    // Manual toggle overrides the global setting for this turn.
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("Step details")).toBeNull();
  });

  it("hides and restores the composer context/quota indicator from showContextUsage", async () => {
    useUiAppearanceStore.setState({
      appearance: { ...DEFAULT_UI_APPEARANCE, showContextUsage: false },
      ready: true,
      error: null,
    });
    render(
      <ComposerContext
        usage={{
          inputTokens: 6_000,
          outputTokens: 0,
          totalTokens: 6_000,
          contextWindow: 200_000,
        }}
      />,
    );
    expect(document.querySelector(".composer__context-slot")).toBeNull();

    act(() => {
      useUiAppearanceStore.setState({
        appearance: { ...DEFAULT_UI_APPEARANCE, showContextUsage: true },
      });
    });
    expect(await screen.findByRole("progressbar")).toBeVisible();
  });
});
