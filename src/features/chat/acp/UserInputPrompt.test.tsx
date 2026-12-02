import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ComponentProps } from "react";

import type { AcpItem, UserInputRequest } from "../../../domain/acp";
import { acpDesktop } from "../../../services/acpDesktop";
import { clearApprovalDecisions } from "../useApprovalSlot";
import { UserInputPrompt } from "./UserInputPrompt";

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

afterEach(() => {
  cleanup();
  clearApprovalDecisions();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const identity = {
  projectId: "project-1",
  chatId: "chat-1",
  sessionId: "session-1",
  turnId: "turn-1",
  runtimeEpoch: "1",
  requestId: "request-1",
};

function questionRequest(
  userInput: UserInputRequest,
  createdAt = 1,
): PermissionProjectionItem {
  return {
    id: "question-item",
    projectId: identity.projectId,
    chatId: identity.chatId,
    sessionId: identity.sessionId,
    turnId: identity.turnId,
    runtimeEpoch: identity.runtimeEpoch,
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "streaming",
    revision: "1",
    createdAt,
    updatedAt: createdAt,
    terminalAt: null,
    kind: "permissionRequest",
    toolState: "waitingForApproval",
    payload: {
      requestId: identity.requestId,
      state: "received",
      label: "Question",
      summary: "Answer the agent's questions",
      offeredOptionKinds: ["allow_once", "reject_once"],
      reason: null,
      userInput,
    },
  } as PermissionProjectionItem;
}

const questions: UserInputRequest = {
  questions: [
    {
      id: "scope",
      header: "Scope",
      question: "Which files should I change?",
      options: [
        { label: "Only tests", description: "Leave production code alone." },
        { label: "Everything", description: "" },
      ],
      allowsOther: true,
      secret: false,
      kind: "text",
      multiSelect: false,
      optional: false,
    },
    {
      id: "token",
      header: "Token",
      question: "Paste the deploy token.",
      allowsOther: false,
      secret: true,
      kind: "text",
      multiSelect: false,
      optional: false,
    },
  ],
};

const submit = () => screen.getByRole("button", { name: /Submit/ });
const nextStep = () => screen.getByRole("button", { name: /Continue/ });

function QuestionCard({
  items,
  ...props
}: Omit<ComponentProps<typeof UserInputPrompt>, "item" | "userInput">) {
  const [item] = items;
  return (
    <UserInputPrompt
      {...props}
      items={items}
      item={item!}
      userInput={item!.payload.userInput!}
    />
  );
}

const field = (
  id: string,
  header: string,
  extra: Partial<UserInputRequest["questions"][number]>,
) => ({
  id,
  header,
  question: "",
  allowsOther: false,
  secret: false,
  kind: "text" as const,
  multiSelect: false,
  optional: false,
  ...extra,
});

describe("UserInputPrompt forms and links", () => {
  it.each(["choice", "confirm", "text", "multiline"] as const)(
    "lets the user fill a %s question through the shared card",
    (kind) => {
      const options = Array.from({ length: 50 }, (_, at) => ({
        label: `Target ${at}: ${"x".repeat(120)}`,
        description: "",
      }));
      render(
        <QuestionCard
          items={[
            questionRequest({
              questions: [
                field("answer", "Target", {
                  kind,
                  ...(kind === "choice" ? { options } : {}),
                  ...(kind === "multiline"
                    ? { initialText: "Saved\ntext" }
                    : {}),
                }),
              ],
            }),
          ]}
        />,
      );
      if (kind === "choice") {
        fireEvent.input(screen.getByRole("searchbox"), {
          target: { value: "Target 49:" },
        });
        expect(screen.getAllByRole("radio")).toHaveLength(1);
        fireEvent.click(screen.getByRole("radio"));
      } else if (kind === "text") {
        fireEvent.input(screen.getByRole("textbox"), {
          target: { value: "Typed text" },
        });
      } else if (kind === "multiline") {
        expect(screen.getByRole("textbox")).toHaveValue("Saved\ntext");
      }
      const action = screen.getByRole("button", {
        name: kind === "confirm" ? /Allow once/ : /Submit/,
      });
      expect(action).toBeEnabled();
      if (kind === "choice") {
        expect(screen.getByRole("radio")).toBeChecked();
        expect(screen.getByTitle(options[49]!.label)).toBeVisible();
      } else if (kind === "confirm") {
        expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
        const card = screen.getByRole("group", { name: "Agent question" });
        fireEvent.keyDown(card, { key: "Enter" });
        expect(fireEvent.keyDown(card, { key: "Enter", repeat: true })).toBe(
          false,
        );
      }
    },
  );
  const answered = () =>
    vi.spyOn(acpDesktop, "answerUserInput").mockResolvedValue({
      ...identity,
      decision: "answer",
      state: "allowPending",
    });

  it("answers checkboxes, yes/no, numbers and an editor, skipping optional fields", () => {
    const answer = answered();
    const options = (...labels: string[]) =>
      labels.map((label) => ({ label, description: "" }));
    render(
      <QuestionCard
        items={[
          questionRequest({
            questions: [
              field("checks", "Checks", {
                options: options("Lint", "Tests"),
                multiSelect: true,
              }),
              field("agree", "Agree", {
                options: options("Yes", "No"),
                kind: "boolean",
              }),
              field("count", "Count", { kind: "integer" }),
              field("notes", "Notes", {
                kind: "multiline",
                initialText: "Line 1\nLine 2",
              }),
              field("nick", "Nickname", { optional: true }),
            ],
          }),
        ]}
      />,
    );
    fireEvent.click(screen.getByRole("checkbox", { name: "Lint" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Tests" }));
    fireEvent.click(nextStep());
    fireEvent.click(screen.getByRole("radio", { name: "Yes" }));
    fireEvent.click(nextStep());
    const count = screen.getByLabelText("Answer: Count");
    fireEvent.input(count, { target: { value: "2.5" } });
    expect(count).toHaveAccessibleDescription("Enter a number.");
    expect(nextStep()).toBeDisabled();
    fireEvent.input(count, { target: { value: "3" } });
    fireEvent.click(nextStep());
    const notes = screen.getByLabelText("Answer: Notes");
    expect(notes.tagName).toBe("TEXTAREA");
    fireEvent.click(nextStep());
    expect(submit()).toBeEnabled();

    fireEvent.click(submit());
    expect(answer).toHaveBeenCalledWith({
      ...identity,
      answers: [
        { questionId: "checks", selectedOptions: ["Lint", "Tests"] },
        { questionId: "agree", selectedOption: "Yes" },
        { questionId: "count", text: "3" },
        { questionId: "notes", text: "Line 1\nLine 2" },
      ],
    });
  });

  it("keeps Submit disabled until answers meet the form's limits", () => {
    const answer = answered();
    const options = (...labels: string[]) =>
      labels.map((label) => ({ label, description: "" }));
    render(
      <QuestionCard
        items={[
          questionRequest({
            questions: [
              field("name", "Name", { limits: { minLength: 2, maxLength: 3 } }),
              field("count", "Count", {
                kind: "integer",
                limits: { minimum: 1, maximum: 5 },
              }),
              field("tags", "Tags", {
                options: options("x", "y", "z"),
                multiSelect: true,
                limits: { minItems: 2 },
              }),
            ],
          }),
        ]}
      />,
    );
    const name = screen.getByLabelText("Answer: Name");
    fireEvent.input(name, { target: { value: "abcd" } });
    expect(name).toHaveAccessibleDescription("Enter from 2 to 3 characters.");
    expect(nextStep()).toBeDisabled();
    fireEvent.input(name, { target: { value: "ab" } });
    fireEvent.click(nextStep());
    const count = screen.getByLabelText("Answer: Count");
    fireEvent.input(count, { target: { value: "9" } });
    expect(count).toHaveAccessibleDescription("Enter a number from 1 to 5.");
    fireEvent.input(count, { target: { value: "0x2" } });
    expect(count).toHaveAccessibleDescription("Enter a number.");
    fireEvent.input(count, { target: { value: "+2" } });
    fireEvent.click(nextStep());
    fireEvent.click(screen.getByRole("checkbox", { name: "x" }));
    expect(screen.getByRole("group", { name: "Tags" })).toHaveTextContent(
      "Choose at least 2 options.",
    );
    expect(submit()).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: "z" }));
    expect(submit()).toBeEnabled();

    fireEvent.click(submit());
    expect(answer).toHaveBeenCalledWith({
      ...identity,
      answers: [
        { questionId: "name", text: "ab" },
        { questionId: "count", text: "+2" },
        { questionId: "tags", selectedOptions: ["x", "z"] },
      ],
    });
  });

  it("shows where a link leads and opens it only on the user's word", () => {
    const answer = answered();
    const deny = vi
      .spyOn(acpDesktop, "resolvePermissionDecision")
      .mockResolvedValue({
        ...identity,
        decision: "deny",
        state: "declinePending",
      });
    render(
      <QuestionCard
        items={[
          questionRequest({
            questions: [],
            url: {
              url: "https://auth.example.com/authorize?state=1",
              host: "auth.example.com",
            },
          }),
        ]}
      />,
    );
    const card = screen.getByRole("group", { name: "Agent link" });
    expect(card).toHaveTextContent("auth.example.com");
    expect(card).toHaveTextContent(
      "https://auth.example.com/authorize?state=1",
    );
    fireEvent.keyDown(card, { key: "Escape" });
    expect(deny).toHaveBeenCalledTimes(1);
    expect(answer).not.toHaveBeenCalled();
  });

  it("opens the link with an empty answer", () => {
    const answer = answered();
    render(
      <QuestionCard
        items={[
          questionRequest({
            questions: [],
            url: { url: "https://auth.example.com/", host: "auth.example.com" },
          }),
        ]}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /Open link/ }));
    expect(answer).toHaveBeenCalledWith({ ...identity, answers: [] });
  });
});

describe("UserInputPrompt", () => {
  it("shows the questions instead of an approval and sends the chosen answers", async () => {
    const answer = vi.spyOn(acpDesktop, "answerUserInput").mockResolvedValue({
      ...identity,
      decision: "answer",
      state: "allowPending",
    });
    const deny = vi.spyOn(acpDesktop, "resolvePermissionDecision");
    render(<QuestionCard items={[questionRequest(questions)]} />);

    const card = screen.getByRole("group", { name: "Agent question" });
    expect(card).toHaveTextContent("Which files should I change?");
    expect(card).toHaveTextContent("Leave production code alone.");
    expect(card).toHaveTextContent("1/2");
    expect(card).not.toHaveTextContent("Allow");
    expect(nextStep()).toBeDisabled();

    fireEvent.click(screen.getByRole("radio", { name: /Only tests/ }));
    expect(nextStep()).toBeEnabled();
    fireEvent.click(nextStep());
    expect(card).toHaveTextContent("Paste the deploy token.");
    expect(card).toHaveTextContent("2/2");
    expect(submit()).toBeDisabled();
    const secret = screen.getByLabelText("Answer: Token");
    expect(secret).toHaveAttribute("type", "password");
    fireEvent.input(secret, { target: { value: "s3cret-value" } });
    expect(submit()).toBeEnabled();
    expect(card.textContent).not.toContain("s3cret-value");
    expect(card.innerHTML).not.toContain("s3cret-value");

    fireEvent.click(submit());
    expect(answer).toHaveBeenCalledWith({
      ...identity,
      answers: [
        { questionId: "scope", selectedOption: "Only tests" },
        { questionId: "token", text: "s3cret-value" },
      ],
    });
    expect(deny).not.toHaveBeenCalled();
    expect(submit()).toBeDisabled();
  });

  it("answers with free text when Other is chosen, and only once it holds text", () => {
    const answer = vi.spyOn(acpDesktop, "answerUserInput").mockResolvedValue({
      ...identity,
      decision: "answer",
      state: "allowPending",
    });
    render(
      <QuestionCard
        items={[questionRequest({ questions: [questions.questions[0]!] })]}
      />,
    );
    fireEvent.click(screen.getByRole("radio", { name: "Other" }));
    const other = screen.getByLabelText("Other answer: Scope");
    fireEvent.input(other, { target: { value: "   " } });
    expect(submit()).toBeDisabled();
    fireEvent.input(other, { target: { value: "Only docs" } });
    fireEvent.click(submit());
    expect(answer).toHaveBeenCalledWith({
      ...identity,
      answers: [{ questionId: "scope", text: "Only docs" }],
    });
  });

  it("declines through the ordinary decline path, by button or Esc", () => {
    const deny = vi
      .spyOn(acpDesktop, "resolvePermissionDecision")
      .mockResolvedValue({
        ...identity,
        decision: "deny",
        state: "declinePending",
      } as never);
    const answer = vi.spyOn(acpDesktop, "answerUserInput");
    render(<QuestionCard items={[questionRequest(questions)]} />);
    fireEvent.keyDown(screen.getByRole("radio", { name: /Only tests/ }), {
      key: "Escape",
    });
    expect(deny).toHaveBeenCalledTimes(1);
    expect(deny).toHaveBeenCalledWith({ ...identity, decision: "deny" });
    fireEvent.click(screen.getByRole("button", { name: "Skip" }));
    expect(deny).toHaveBeenCalledTimes(1);
    expect(answer).not.toHaveBeenCalled();
  });

  it("cancels from the header the same way Skip declines", () => {
    const deny = vi
      .spyOn(acpDesktop, "resolvePermissionDecision")
      .mockResolvedValue({
        ...identity,
        decision: "deny",
        state: "declinePending",
      } as never);
    const answer = vi.spyOn(acpDesktop, "answerUserInput");
    render(<QuestionCard items={[questionRequest(questions)]} />);
    const cancel = screen.getByRole("button", { name: "Cancel question" });
    fireEvent.click(cancel);
    expect(deny).toHaveBeenCalledWith({ ...identity, decision: "deny" });
    expect(cancel).toBeDisabled();
    expect(screen.getByRole("button", { name: "Skip" })).toBeDisabled();
    expect(answer).not.toHaveBeenCalled();
  });

  it("collapses to its header without losing a typed answer, and ignores 1-4 while collapsed", () => {
    render(
      <QuestionCard
        items={[questionRequest({ questions: [questions.questions[0]!] })]}
      />,
    );
    const card = screen.getByRole("group", { name: "Agent question" });
    fireEvent.click(screen.getByRole("radio", { name: "Other" }));
    fireEvent.input(screen.getByLabelText("Other answer: Scope"), {
      target: { value: "Only docs" },
    });
    const collapse = screen.getByRole("button", { name: "Collapse question" });
    fireEvent.click(collapse);
    expect(collapse).toHaveAttribute("aria-expanded", "false");
    expect(card).toHaveAttribute("data-collapsed");
    fireEvent.keyDown(collapse, { key: "1" });
    expect(screen.getByRole("radio", { name: /Only tests/ })).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: "Expand question" }));
    expect(card).not.toHaveAttribute("data-collapsed");
    expect(screen.getByLabelText("Other answer: Scope")).toHaveValue(
      "Only docs",
    );
    expect(submit()).toBeEnabled();
  });

  it("counts down an auto-resolution window with one timer, cleared on unmount", () => {
    vi.useFakeTimers({ now: 100_000 });
    const { unmount } = render(
      <QuestionCard
        items={[
          questionRequest({ ...questions, autoResolutionMs: 65_000 }, 100_000),
        ]}
      />,
    );
    expect(screen.getByText("Closes unanswered in 1:05")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(60_000));
    expect(screen.getByText("Closes unanswered in 0:05")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(5_000));
    expect(screen.getByText("Closing unanswered…")).toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(0);
    unmount();
  });

  it("clears its timer when the card unmounts early", () => {
    vi.useFakeTimers({ now: 50_000 });
    const { unmount } = render(
      <QuestionCard
        items={[
          questionRequest({ ...questions, autoResolutionMs: 30_000 }, 50_000),
        ]}
      />,
    );
    expect(screen.getByText("Closes unanswered in 0:30")).toBeInTheDocument();
    unmount();
    // Short-lived timeouts settle; an uncleared interval would remain.
    vi.advanceTimersByTime(1_000);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps a chosen option when focus only passes through the Other field", () => {
    render(
      <QuestionCard
        items={[questionRequest({ questions: [questions.questions[0]!] })]}
      />,
    );
    const option = screen.getByRole("radio", { name: /Everything/ });
    fireEvent.click(option);
    const other = screen.getByLabelText("Other answer: Scope");
    fireEvent.focus(other);
    fireEvent.blur(other);
    expect(option).toBeChecked();
    expect(submit()).toBeEnabled();
    fireEvent.input(other, { target: { value: "Only docs" } });
    expect(screen.getByRole("radio", { name: "Other" })).toBeChecked();
  });

  it("explains a free-text answer over the byte limit and keeps Submit off", () => {
    render(
      <QuestionCard
        items={[questionRequest({ questions: [questions.questions[0]!] })]}
      />,
    );
    const other = screen.getByLabelText("Other answer: Scope");
    // 6,000 CJK characters are 18,000 UTF-8 bytes.
    fireEvent.input(other, { target: { value: "字".repeat(6_000) } });
    expect(other).toHaveAttribute("aria-invalid", "true");
    expect(other).toHaveAccessibleDescription(
      "Too long to send: answers are limited to 16,384 bytes.",
    );
    expect(submit()).toBeDisabled();
    fireEvent.input(other, { target: { value: "字".repeat(1_000) } });
    expect(screen.queryByText(/Too long to send/)).toBeNull();
    expect(submit()).toBeEnabled();
  });

  it("lets a key held inside the card repeat in its fields, but not one held from outside", () => {
    render(<QuestionCard items={[questionRequest(questions)]} />);
    fireEvent.click(screen.getByRole("button", { name: "Next question" }));
    const field = screen.getByLabelText("Answer: Token");
    expect(fireEvent.keyDown(field, { key: "ArrowLeft", repeat: true })).toBe(
      false,
    );
    expect(fireEvent.keyDown(field, { key: "Backspace" })).toBe(true);
    expect(fireEvent.keyDown(field, { key: "Backspace", repeat: true })).toBe(
      true,
    );
  });

  it("steps across multi-question cards with arrows, 1-9 hotkeys, inline code, and inline Other input", () => {
    const answer = vi.spyOn(acpDesktop, "answerUserInput").mockResolvedValue({
      ...identity,
      decision: "answer",
      state: "allowPending",
    });
    const multi: UserInputRequest = {
      questions: [
        {
          id: "q1",
          header: "Screenshots",
          question:
            "Which screenshots in `docs/screenshots/` should be committed?",
          options: [
            {
              label:
                "(Recommended) Commit only `agent-mode.png` and `editor-mode.png` (leave out `agent.png` and `editor.png`)",
              description: "",
            },
            { label: "Commit all four screenshots", description: "" },
          ],
          allowsOther: true,
          secret: false,
          kind: "text",
          multiSelect: false,
          optional: false,
        },
        {
          id: "q2",
          header: "Confirm",
          question: "Ship to `main` after checks?",
          options: [
            { label: "Yes", description: "" },
            { label: "No", description: "" },
          ],
          allowsOther: true,
          secret: false,
          kind: "text",
          multiSelect: false,
          optional: false,
        },
      ],
    };
    const { container } = render(
      <QuestionCard items={[questionRequest(multi)]} />,
    );
    const card = screen.getByRole("group", { name: "Agent question" });
    expect(screen.getByText("1/2")).toBeVisible();
    expect(container.querySelector("header code")?.textContent).toBe(
      "docs/screenshots/",
    );
    const firstOther = screen.getByLabelText("Other answer: Screenshots");
    expect(firstOther).toBeVisible();
    expect(firstOther).toHaveAttribute(
      "placeholder",
      "Other (write your answer)",
    );
    // Long option wraps without 96-character truncation.
    expect(card).toHaveTextContent("leave out agent.png and editor.png");
    // Number key selects option 1 even on a multi-question request.
    fireEvent.keyDown(card, { key: "1" });
    expect(nextStep()).toBeEnabled();
    fireEvent.click(nextStep());
    expect(screen.getByText("2/2")).toBeVisible();
    // Pressing key 3 selects the inline Other row on step 2.
    fireEvent.keyDown(card, { key: "3" });
    const otherInput = screen.getByLabelText("Other answer: Confirm");
    fireEvent.input(otherInput, { target: { value: "After review" } });
    // Previous/Next arrows preserve both steps' answers.
    fireEvent.click(screen.getByRole("button", { name: "Previous question" }));
    expect(screen.getByText("1/2")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Next question" }));
    expect(screen.getByText("2/2")).toBeVisible();
    expect(submit()).toBeEnabled();
    fireEvent.click(submit());
    expect(answer).toHaveBeenCalledWith({
      ...identity,
      answers: [
        {
          questionId: "q1",
          selectedOption:
            "(Recommended) Commit only `agent-mode.png` and `editor-mode.png` (leave out `agent.png` and `editor.png`)",
        },
        { questionId: "q2", text: "After review" },
      ],
    });
  });
});
