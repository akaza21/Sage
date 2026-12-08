import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import { DEFAULT_OVERVIEW_SECTION_PREFERENCES } from "../../services/overviewPreferences";
import { useOverviewStore } from "../../shared/state/overviewStore";
import { OverviewBackgroundTasks } from "./OverviewBackgroundTasks";
import { OverviewCustomizeMenu } from "./OverviewCustomizeMenu";
import { OverviewPullRequestsSection } from "./OverviewPullRequestsSection";

const KEY_RUN = "0123456789abcdef01234567";
const KEY_DONE = "fedcba9876543210fedcba98";

beforeEach(() => {
  useOverviewStore.setState({
    loadedPreferences: true,
    preferences: { ...DEFAULT_OVERVIEW_SECTION_PREFERENCES },
    prsByChat: {},
    prByUrl: {},
    goalsByChat: {},
    openByChat: {},
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Overview extensions", () => {
  it("OverviewPullRequestsSection collapses past 4 rows, expands on See all, and shows PR hover card", async () => {
    const prs = [101, 102, 103, 104, 105].map((n) => ({
      url: `https://github.com/acme/sage/pull/${n}`,
      label: `acme/sage#${n}`,
    }));
    useOverviewStore.setState({
      prsByChat: {
        "chat-pr": [
          {
            number: 101,
            repo: "acme/sage",
            url: "https://github.com/acme/sage/pull/101",
            title: "Ship Overview Parity",
            state: "open",
            headRef: "feat/overview",
            baseRef: "main",
            author: "pragyash",
            bodyPreview: "Implements OV-01 through OV-10.",
          },
          {
            number: 102,
            repo: "acme/sage",
            url: "https://github.com/acme/sage/pull/102",
            title: "Merged perf PR",
            state: "merged",
          },
        ],
      },
    });

    render(
      <OverviewPullRequestsSection
        chatId="chat-pr"
        prs={prs}
        finish={(run) => run()}
      />,
    );

    const openBtn = await screen.findByText(/Ship Overview Parity/i);
    expect(openBtn).toBeVisible();
    expect(screen.queryByText(/#105/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "See all" }));
    expect(screen.getByText(/acme\/sage#105/)).toBeVisible();

    const firstRow = openBtn.closest(".overview-pr__row")!;
    fireEvent.mouseEnter(firstRow);
    const tooltip = await screen.findByRole("tooltip");
    expect(tooltip).toHaveTextContent("Ship Overview Parity");
    expect(tooltip).toHaveTextContent("feat/overview");
    expect(tooltip).toHaveTextContent("pragyash");
    expect(tooltip).toHaveTextContent("Implements OV-01 through OV-10.");
  });

  it("OverviewCustomizeMenu renders checkmarks and toggles section visibility", async () => {
    render(
      <OverviewCustomizeMenu
        preferences={DEFAULT_OVERVIEW_SECTION_PREFERENCES}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Customize overview sections" }),
    );
    const progressItem = screen.getByRole("menuitemcheckbox", {
      name: "Progress",
    });
    const uploadsItem = screen.getByRole("menuitemcheckbox", {
      name: "Uploads",
    });
    expect(progressItem).toHaveAttribute("aria-checked", "true");
    expect(uploadsItem).toHaveAttribute("aria-checked", "false");

    fireEvent.click(uploadsItem);
    await waitFor(() =>
      expect(useOverviewStore.getState().preferences.uploads).toBe(true),
    );
  });

  it("OverviewBackgroundTasks pins running rows first and shows monospace command hover card", async () => {
    const page = {
      projectId: "proj-1",
      chatId: "chat-bg",
      currentSessionId: "sess-1",
      sessions: [
        {
          id: "sess-1",
          runtimeEpoch: 1,
          capabilities: { backgroundTaskOutputRead: true },
        },
      ],
      turns: [],
      sessionSurface: {
        activities: [
          {
            key: KEY_DONE,
            kind: "backgroundTask",
            label: "Completed lint",
            state: "completed",
            progress: null,
            commandLine: "npm run lint",
            stoppable: false,
          },
          {
            key: KEY_RUN,
            kind: "backgroundTask",
            label: "Watch tests",
            state: "running",
            progress: "Watching 14 files",
            commandLine: "npx vitest --watch",
            stoppable: true,
          },
        ],
      },
    } as unknown as AcpChatPage;

    render(<OverviewBackgroundTasks chatId="chat-bg" page={page} />);
    const items = screen.getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0]).toHaveTextContent("Watch tests");
    expect(items[1]).toHaveTextContent("Completed lint");

    fireEvent.mouseEnter(items[0]);
    const tip = await screen.findByRole("tooltip");
    expect(tip).toHaveTextContent("$ npx vitest --watch");
    expect(tip).toHaveTextContent("Watching 14 files");
  });
});
