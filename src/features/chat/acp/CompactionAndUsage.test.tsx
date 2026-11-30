import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { decodeProviderUsageSummary } from "../../../services/acpProviderUsageDesktop";
import { TurnSessionActivities } from "./TurnSessionActivities";

afterEach(cleanup);

describe("compaction timeline divider and provider usage decoder", () => {
  it("renders compaction session activities as a clean horizontal divider chip", () => {
    const { container } = render(
      <TurnSessionActivities
        activities={[
          {
            kind: "compaction",
            label: "Context compacted",
            state: "completed",
            progress: "120000 \u2192 ~38000 tokens",
          },
        ]}
      />,
    );
    const divider = container.querySelector(".acp-compaction-divider");
    expect(divider).not.toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent(
      "Context compacted · 120000 → ~38000 tokens",
    );
  });

  it("omits backgroundTask activities handled by SessionSurfacePanel", () => {
    const { container } = render(
      <TurnSessionActivities
        activities={[
          {
            kind: "backgroundTask",
            label: "Run clippy default and pedantic",
            state: "completed",
            progress: 'Background command "Run clippy" completed',
          },
        ]}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("decodes durable SQLite provider usage summaries strictly within bounds", () => {
    const valid = decodeProviderUsageSummary({
      quotas: [
        {
          harnessId: "codex",
          plan: "Plus",
          limitReached: false,
          updatedAtMs: 1000,
          windows: [
            {
              windowMinutes: 300,
              usedPercent: 35,
              resetsAtMs: 5000,
              updatedAtMs: 1000,
            },
          ],
        },
      ],
      providers: [
        {
          providerId: "openrouter",
          label: "OpenRouter",
          harnesses: ["pi"],
          day: {
            inputTokens: 100,
            outputTokens: 50,
            cacheReadTokens: 0,
            cacheWriteTokens: 0,
            totalTokens: 150,
            costUsd: 0.01,
            turnCount: 1,
          },
          week: {
            inputTokens: 100,
            outputTokens: 50,
            cacheReadTokens: 0,
            cacheWriteTokens: 0,
            totalTokens: 150,
            costUsd: 0.01,
            turnCount: 1,
          },
          dailyUsdCap: 5,
          weeklyUsdCap: null,
          lastRecordedAtMs: 1000,
        },
      ],
      updatedAtMs: 1000,
    });
    expect(valid?.quotas[0]?.harnessId).toBe("codex");
    expect(valid?.providers[0]?.providerId).toBe("openrouter");
    expect(decodeProviderUsageSummary({ quotas: "bad" })).toBeNull();
  });
});
