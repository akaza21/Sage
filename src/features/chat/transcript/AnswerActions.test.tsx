import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import { snapshotPage } from "../../../app/chat/agentDiff.fixture";
import type { AcpChatPage, TurnProjection } from "../../../domain/acp";
import "../acp/projection/AcpChatProjection";
import { AcpChatPresentation } from "../acp/AcpChatPresentation";
import { InheritedTurns } from "../conversation/ForkHistory";
import { page, textItem } from "../acp/acpProjection.fixture";
import { AnswerCopyFeedback } from "./AnswerActions";
import { ConversationRequestContext } from "../home/newProjectChat";

afterEach(() => {
  acpProjectionStoreFor("chat-1").setState({ page: null });
  vi.unstubAllGlobals();
});

function twoTurns(): AcpChatPage {
  const projection = page("completed");
  const first = projection.turns[0];
  const second: TurnProjection = {
    ...first,
    id: "turn-2" as TurnProjection["id"],
    ordinal: 2,
    items: [
      {
        ...textItem(),
        id: "item-second" as never,
        createdAt: Date.UTC(2026, 7, 31, 9, 40),
        payload: { role: "assistant", text: "Second answer" },
      },
    ],
  };
  return { ...projection, turns: [first, second] };
}

function presentation(projection: AcpChatPage) {
  return render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
}

const turnSection = (ordinal: number) =>
  screen.getByRole("region", { name: `Turn ${ordinal}` });

it("completes without a placeholder row before the worked summary", async () => {
  const projection = forkable(page("completed"));
  projection.sessions[0].capabilities.rewind = {
    effects: { conversation: true, files: false },
    targets: "anyTurn",
    forkAt: true,
    onResume: false,
  };
  const turn = projection.turns[0];
  turn.terminalAt = 5001;
  turn.items = [
    {
      ...textItem(),
      id: "prompt" as never,
      ordinal: 0,
      lifecycle: "completed",
      payload: { role: "user", text: "Check this change" },
    },
    {
      ...textItem(),
      id: "thought" as never,
      ordinal: 1,
      kind: "thoughtSummary",
      lifecycle: "streaming",
      payload: { summary: "" },
    },
    {
      ...textItem(),
      id: "empty" as never,
      ordinal: 2,
      payload: { role: "assistant", text: "" },
    },
    { ...textItem(), ordinal: 3, lifecycle: "completed" },
  ];
  presentation(projection);
  const prompt = await screen.findByText("Check this change");
  const trigger = await within(turnSection(1)).findByRole("button", {
    name: "Message actions",
  });
  const summary = within(turnSection(1))
    .getByText("Worked for 5s")
    .closest(".chat-transcript-work")!;
  // The ellipsis is an intentional prompt action, never a standalone row.
  const promptRow = prompt.closest(".acp-message")!.parentElement!;
  expect(promptRow).toContainElement(trigger);
  expect(promptRow.nextElementSibling).toBe(summary);
  expect(
    turnSection(1).querySelector('[data-activity-kind="thought"]'),
  ).toBeNull();
  expect(
    turnSection(1).querySelector('.acp-message[data-item-id="empty"]'),
  ).toBeNull();
});

it("keeps a copy row under every completed answer, the latest included", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  presentation(twoTurns());
  const row = within(turnSection(1)).getByRole("group", {
    name: "Message actions",
  });
  expect(
    within(turnSection(2)).getByRole("group", { name: "Message actions" }),
  ).toBeVisible();
  await act(async () => {
    fireEvent.click(within(row).getByRole("button", { name: "Copy" }));
  });
  expect(writeText).toHaveBeenCalledWith("Normalized answer");
  expect(within(row).getByRole("button", { name: "Copied" })).toBeVisible();
});

it("closes a Turn with its action row, after its edited files", async () => {
  const projection = snapshotPage();
  const [edit] = projection.turns[0].items;
  const answer = { ...textItem(), ordinal: 2 };
  const latest = twoTurns().turns[1];
  projection.turns = [
    { ...projection.turns[0], items: [edit, answer] },
    { ...latest, sessionId: projection.turns[0].sessionId },
  ];
  presentation(projection);
  const turn = turnSection(1);
  const files = await within(turn).findByRole("region", {
    name: "Edited files",
  });
  const row = within(turn).getByRole("group", { name: "Message actions" });
  expect(
    files.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(turn.lastElementChild).toBe(row);
});

async function moreItems(row: HTMLElement) {
  fireEvent.click(
    await within(row).findByRole("button", { name: "More actions" }),
  );
  const menu = await screen.findByRole("menu", { name: "Answer actions" });
  const items = within(menu)
    .getAllByRole("menuitem")
    .map((item) => item.textContent);
  fireEvent.keyDown(menu, { key: "Escape" });
  return items;
}

const forkable = (projection: AcpChatPage): AcpChatPage => ({
  ...projection,
  sessions: [
    {
      id: "session-1",
      runtimeEpoch: "2",
      residency: "hot",
      capabilities: {
        rewind: {
          effects: { conversation: false, files: false },
          targets: "latestTurn",
          forkAt: true,
          onResume: false,
        },
      },
    },
  ] as never,
});

it('hides redundant "…" on an earlier answer when fork is not offered', () => {
  presentation(forkable(twoTurns()));
  const row = within(turnSection(1)).getByRole("group", {
    name: "Message actions",
  });
  expect(within(row).getByRole("button", { name: "Copy" })).toBeEnabled();
  expect(
    within(row).queryByRole("button", { name: "More actions" }),
  ).toBeNull();
});

it('keeps Copy usable and omits redundant "…" on inherited fork answers', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const { container } = render(<InheritedTurns page={forkable(twoTurns())} />);
  const rows = await screen.findAllByRole("group", { name: "Message actions" });
  expect(rows).toHaveLength(2);
  rows.forEach((row, index) => {
    const turn = row.closest("section");
    expect(turn).not.toBeNull();
    expect(turn).toHaveAccessibleName(`Turn ${index + 1}`);
    expect(turn).toContainElement(
      container.querySelectorAll<HTMLElement>(".acp-turn")[index],
    );
  });
  for (const turn of container.querySelectorAll(".acp-turn"))
    expect(turn).toHaveAttribute("inert");
  for (const row of rows) expect(row.closest("[inert]")).toBeNull();
  expect(
    within(rows[1]).queryByRole("button", { name: "More actions" }),
  ).toBeNull();
  await act(async () => {
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Copy" }));
  });
  expect(writeText).toHaveBeenCalledWith("Second answer");
});

it("announces Copy on an inherited answer through the transcript's feedback", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const announce = vi.fn();
  render(
    <AnswerCopyFeedback.Provider value={announce}>
      <InheritedTurns page={twoTurns()} />
    </AnswerCopyFeedback.Provider>,
  );
  const rows = await screen.findAllByRole("group", { name: "Message actions" });
  await act(async () => {
    fireEvent.click(within(rows[0]).getByRole("button", { name: "Copy" }));
  });
  expect(announce).toHaveBeenCalledExactlyOnceWith("Copied");
});

it("shows the answer's own time in the row, and none without a real time", () => {
  const projection = twoTurns();
  presentation(projection);
  const time = within(
    within(turnSection(1)).getByRole("group", { name: "Message actions" }),
  ).getByText(
    new Intl.DateTimeFormat(undefined, {
      hour: "numeric",
      minute: "2-digit",
    }).format(Date.UTC(2026, 7, 31, 9, 5)),
  );
  expect(time.tagName).toBe("TIME");
  expect(time).toHaveAttribute(
    "datetime",
    new Date(Date.UTC(2026, 7, 31, 9, 5)).toISOString(),
  );
  expect(time).toHaveClass("chat-transcript-actions__time");
  cleanup();

  const timed = twoTurns();
  const untimed: AcpChatPage = {
    ...timed,
    turns: [
      { ...timed.turns[0], items: [{ ...textItem(), createdAt: 0 }] },
      timed.turns[1],
    ],
  };
  presentation(untimed);
  expect(
    within(turnSection(1))
      .getByRole("group", { name: "Message actions" })
      .querySelector("time"),
  ).toBeNull();
});

it("retains the owner-requested Retry on a successful native answer", () => {
  const onRetry = vi.fn();
  const projection = page("completed");
  const ui = (retry?: () => void) => (
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
      onRetry={retry}
    />
  );
  const { rerender } = render(ui(onRetry));
  const row = screen.getByRole("group", { name: "Message actions" });
  fireEvent.click(within(row).getByRole("button", { name: "Retry" }));
  expect(onRetry).toHaveBeenCalledOnce();
  expect(within(row).getByRole("button", { name: "Copy" })).toBeVisible();
  rerender(ui());
  expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
});

it("offers Retry and Branch only on the latest answer, following its session's residency", async () => {
  const projection = forkable(twoTurns());
  const ui = (next: AcpChatPage) => (
    <ConversationRequestContext.Provider value={vi.fn()}>
      <AcpChatPresentation
        page={next}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
        onRetry={vi.fn()}
      />
    </ConversationRequestContext.Provider>
  );
  const { rerender } = render(ui(projection));
  const row = (ordinal: number) =>
    within(turnSection(ordinal)).getByRole("group", {
      name: "Message actions",
    });
  expect(within(row(1)).queryByRole("button", { name: "Retry" })).toBeNull();
  expect(within(row(2)).getByRole("button", { name: "Retry" })).toBeVisible();
  expect(
    within(row(1)).queryByRole("button", { name: "More actions" }),
  ).toBeNull();
  expect(await moreItems(row(2))).toEqual(["Branch in new chat"]);

  // A rewind at any turn keeps the fork through the latest answer.
  const anyTurn: AcpChatPage = {
    ...projection,
    sessions: projection.sessions.map((session) => ({
      ...session,
      capabilities: {
        rewind: {
          effects: { conversation: true, files: false },
          targets: "anyTurn",
          forkAt: true,
          onResume: false,
          forkLatest: true,
        },
      },
    })) as never,
  };
  await act(async () => {
    acpProjectionStoreFor(projection.chatId).setState({ page: anyTurn });
  });
  rerender(ui(anyTurn));
  expect(
    within(row(1)).queryByRole("button", { name: "More actions" }),
  ).toBeNull();
  expect(await moreItems(row(2))).toEqual(["Branch in new chat"]);

  const parked: AcpChatPage = {
    ...projection,
    sessions: projection.sessions.map((session) => ({
      ...session,
      residency: "cold",
    })) as never,
  };
  await act(async () => {
    acpProjectionStoreFor(projection.chatId).setState({ page: parked });
  });
  rerender(ui(parked));
  expect(
    within(row(2)).queryByRole("button", { name: "More actions" }),
  ).toBeNull();
});

it("shows inline Undo to this point next to Copy on rewindable user prompts (AGY layout)", async () => {
  const undoId =
    "turn-6f9619ff-8b86-d011-b42d-00cf4fc964ff" as AcpChatPage["turns"][number]["id"];
  const base = forkable(page("completed"));
  base.sessions[0].capabilities.rewind = {
    effects: { conversation: true, files: true },
    targets: "anyUserMessage",
    forkAt: false,
    onResume: true,
  };
  const promptTurn: TurnProjection = {
    ...base.turns[0],
    id: undoId,
    terminalAt: 5001,
    conversationTarget: true,
    items: [
      {
        ...textItem(),
        id: "prompt-1" as never,
        ordinal: 0,
        lifecycle: "completed",
        payload: { role: "user", text: "Revert from here" },
      },
      { ...textItem(), ordinal: 1, lifecycle: "completed" },
    ],
  };
  const requested = vi.fn();
  render(
    <ConversationRequestContext.Provider value={requested}>
      <AcpChatPresentation
        page={{ ...base, turns: [promptTurn] }}
        projectRoots={[]}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        retentionIncomplete={false}
        onRetry={vi.fn()}
      />
    </ConversationRequestContext.Provider>,
  );
  const promptRow = screen.getByRole("group", { name: "Prompt actions" });
  const undoBtn = await within(promptRow).findByRole("button", {
    name: "Undo to this point",
  });
  expect(undoBtn).toHaveAttribute("data-tooltip", "Undo to this point");
  const promptButtons = within(promptRow)
    .getAllByRole("button")
    .map((btn) => btn.getAttribute("aria-label"));
  expect(promptButtons).toEqual(["Copy prompt", "Undo to this point"]);
  fireEvent.click(undoBtn);
  expect(requested).toHaveBeenCalledWith({
    kind: "rewind",
    chatId: base.chatId,
    turnId: undoId,
    text: "Revert from here",
  });
  const answerRow = screen.getByRole("group", { name: "Message actions" });
  expect(
    within(answerRow).queryByRole("button", { name: "Undo last turn" }),
  ).toBeNull();
});

it("gives the latest answer the same timed row", () => {
  presentation(page("completed"));
  const row = screen.getByRole("group", { name: "Message actions" });
  expect(
    row.querySelector("time.chat-transcript-actions__time"),
  ).toHaveAttribute(
    "datetime",
    new Date(Date.UTC(2026, 7, 31, 9, 5)).toISOString(),
  );
});

it("labels multi-session 0-based turns 1-based without duplicate Turn 0 regions", () => {
  const base = twoTurns();
  const multiSession: AcpChatPage = {
    ...base,
    turns: [
      { ...base.turns[0], ordinal: 0, sessionId: "session-1" as never },
      { ...base.turns[1], ordinal: 0, sessionId: "session-2" as never },
    ],
  };
  presentation(multiSession);
  expect(screen.queryByRole("region", { name: "Turn 0" })).toBeNull();
  expect(turnSection(1)).toHaveAttribute("data-turn-ordinal", "0");
  expect(turnSection(2)).toHaveAttribute("data-turn-ordinal", "0");
});
