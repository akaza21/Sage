import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { AcpItem, UserInputQuestion } from "../../../domain/acp";
import { PermissionItem } from "./PermissionItem";

afterEach(cleanup);

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

const framework: UserInputQuestion = {
  id: "framework",
  header: "Framework",
  question: "Which test framework should I use?",
  options: [
    { label: "Jest", description: "" },
    { label: "Vitest", description: "" },
  ],
  allowsOther: true,
  secret: false,
  kind: "choice",
  multiSelect: false,
  optional: false,
};

const token: UserInputQuestion = {
  id: "token",
  header: "Token",
  question: "Paste the deploy token.",
  allowsOther: false,
  secret: true,
  kind: "text",
  multiSelect: false,
  optional: false,
};

function settled(
  state: PermissionProjectionItem["payload"]["state"],
  questions: readonly UserInputQuestion[],
  answers?: PermissionProjectionItem["payload"]["answers"],
): PermissionProjectionItem {
  return {
    id: "question-item",
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    turnId: "turn-1",
    runtimeEpoch: "1",
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 1,
    updatedAt: 2,
    terminalAt: 2,
    kind: "permissionRequest",
    toolState: state === "resolvedDeclined" ? "declined" : "completed",
    payload: {
      requestId: "request-1",
      state,
      label: "Question",
      summary: "Answer the agent's questions",
      userInput: { questions },
      ...(answers ? { answers } : {}),
    },
  } as PermissionProjectionItem;
}

describe("AnsweredQuestions", () => {
  it("keeps a closed 'N questions' row that opens to each question and its kept answer, never a secret one", () => {
    render(
      <PermissionItem
        item={settled(
          "resolvedAllowed",
          [framework, token],
          [
            { questionId: "token", text: "s3cret-value" },
            { questionId: "framework", selectedOption: "Vitest" },
          ],
        )}
      />,
    );
    const row = screen.getByRole("group", { name: "Agent questions" });
    const details = row.querySelector("details")!;
    expect(details.open).toBe(false);
    expect(row).toHaveTextContent(/^2 questions/);
    expect(row).not.toHaveTextContent("Allowed");
    expect(
      screen.queryByRole("group", { name: "Permission request" }),
    ).toBeNull();

    fireEvent.click(screen.getByText("2 questions"));
    expect(details.open).toBe(true);
    expect(row).toHaveTextContent("Which test framework should I use?");
    // Matched by questionId, not by position.
    expect(row).toHaveTextContent(
      "Which test framework should I use?VitestPaste the deploy token.",
    );
    expect(row.innerHTML).not.toContain("s3cret-value");
  });

  it("shows only the question when the answer is not kept, and marks a skipped card", () => {
    const { rerender } = render(
      <PermissionItem item={settled("resolvedAllowed", [framework])} />,
    );
    const row = screen.getByRole("group", { name: "Agent questions" });
    expect(row).toHaveTextContent(
      /^1 questionWhich test framework should I use\?$/,
    );

    rerender(
      <PermissionItem item={settled("resolvedDeclined", [framework])} />,
    );
    expect(row).toHaveTextContent(/^1 question· Skipped/);
  });

  it("leaves a yes/no confirmation as a permission row", () => {
    render(
      <PermissionItem
        item={settled("resolvedAllowed", [
          { ...framework, kind: "confirm", options: undefined },
        ])}
      />,
    );
    expect(screen.queryByRole("group", { name: "Agent questions" })).toBeNull();
    expect(
      screen.getByRole("group", { name: "Permission request" }),
    ).toHaveTextContent("Allowed");
  });
});
