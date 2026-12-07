import type { AcpItem, UserInputAnswer } from "../../../../domain/acp";
import { MessageSquare } from "../../../../ui/leanIcons";
import "./answered-questions.css";

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

/** A settled question request: one that asks questions, not a confirmation. */
export function asksQuestions(item: PermissionProjectionItem) {
  const request = item.payload.userInput;
  return Boolean(
    request &&
    !request.url &&
    request.questions.length > 0 &&
    !(
      request.questions.length === 1 && request.questions[0]!.kind === "confirm"
    ),
  );
}

function answerText(answer: UserInputAnswer | undefined) {
  if (!answer) return null;
  if (answer.selectedOption) return answer.selectedOption;
  if (answer.selectedOptions?.length) return answer.selectedOptions.join(", ");
  return answer.text?.trim() ? answer.text : null;
}

function outcome(item: PermissionProjectionItem, unanswered: boolean) {
  if (unanswered) return "Not answered";
  if (item.lifecycle === "failed" && item.toolState === "failed")
    return "Failed closed";
  switch (item.payload.state) {
    case "cancelled":
      return "Cancelled";
    case "declinePending":
    case "declineCommitted":
    case "resolvedDeclined":
      return "Skipped";
    default:
      return null;
  }
}

/**
 * The transcript's read-only record of an answered question card: a bordered
 * "N questions" row that opens to each question and, where the projection
 * holds it, the chosen answer.
 */
export function AnsweredQuestions({
  item,
  unanswered,
}: {
  item: PermissionProjectionItem;
  unanswered: boolean;
}) {
  const questions = item.payload.userInput!.questions;
  const answers = item.payload.answers ?? [];
  const status = outcome(item, unanswered);
  const count = `${questions.length} ${questions.length === 1 ? "question" : "questions"}`;
  return (
    <article
      className="acp-answered-questions"
      role="group"
      aria-label="Agent questions"
      data-activity-state={item.toolState}
      data-acp-item-id={item.id}
    >
      <details>
        <summary>
          <MessageSquare size={14} aria-hidden="true" />
          <span>{count}</span>
          {status ? (
            <span className="acp-answered-questions__status">· {status}</span>
          ) : null}
        </summary>
        <ul>
          {questions.map((question) => {
            const answer = question.secret
              ? null
              : answerText(
                  answers.find((entry) => entry.questionId === question.id),
                );
            return (
              <li key={question.id}>
                <p>{question.question || question.header}</p>
                {answer ? (
                  <p className="acp-answered-questions__answer">{answer}</p>
                ) : null}
              </li>
            );
          })}
        </ul>
      </details>
    </article>
  );
}
