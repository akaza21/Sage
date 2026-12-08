import { useCallback, useRef, type KeyboardEvent } from "react";
import type { AcpItem } from "../../domain/acp";
import { Check, MessageSquare, XCircle } from "../../ui/leanIcons";
import {
  dispatchCaptureChatOwnership,
  dispatchSetChatComposer,
  readChatUiById,
} from "../../app/workbenchReads";
import type {
  TaskProgressStatus,
  TaskProgressStep,
  TaskProgressSummary,
} from "./taskResourceProjection";
import "./overview-progress.css";

const STEP_NAV_KEYS = new Set(["ArrowDown", "ArrowUp", "Home", "End"]);
const FLASH_DURATION_MS = 1600;

let activeFlashTimer: ReturnType<typeof setTimeout> | null = null;
let activeFlashTarget: HTMLElement | null = null;

const statusCopy: Record<TaskProgressStatus, string> = {
  completed: "Completed",
  inProgress: "In progress",
  pending: "Pending",
  failed: "Failed",
};

function scrollToTurn(chatId: string, turnId: string | undefined) {
  if (!turnId || typeof document === "undefined") return false;
  const escapedTurn =
    typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(turnId)
      : turnId;
  const escapedChat =
    typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(chatId)
      : chatId;
  const target =
    document.querySelector<HTMLElement>(
      `.agent-chat-pane[data-chat-id="${escapedChat}"] .acp-turn[data-turn-id="${escapedTurn}"]`,
    ) ??
    document.querySelector<HTMLElement>(
      `.acp-turn[data-turn-id="${escapedTurn}"]`,
    );
  if (!target) return false;
  target.scrollIntoView?.({ behavior: "smooth", block: "center" });
  if (activeFlashTimer) clearTimeout(activeFlashTimer);
  activeFlashTarget?.removeAttribute("data-progress-focus");
  target.setAttribute("data-progress-focus", "true");
  activeFlashTarget = target;
  activeFlashTimer = setTimeout(() => {
    target.removeAttribute("data-progress-focus");
    if (activeFlashTarget === target) activeFlashTarget = null;
    activeFlashTimer = null;
  }, FLASH_DURATION_MS);
  return true;
}

function askAboutStep(chatId: string, stepLabel: string): boolean {
  const intent = dispatchCaptureChatOwnership(chatId);
  if (!intent) return false;
  const existing = readChatUiById()[chatId]?.composerText?.trim() ?? "";
  const quote = `Regarding step "${stepLabel}": `;
  const nextText = existing ? `${existing}\n${quote}` : quote;
  if (!dispatchSetChatComposer(intent, nextText)) return false;
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => {
      const escapedChat =
        typeof CSS !== "undefined" && typeof CSS.escape === "function"
          ? CSS.escape(chatId)
          : chatId;
      const field =
        document.querySelector<HTMLTextAreaElement>(
          `.agent-chat-pane[data-chat-id="${escapedChat}"] form.composer textarea`,
        ) ??
        document.querySelector<HTMLTextAreaElement>("form.composer textarea");
      if (field) {
        field.focus();
        field.setSelectionRange(field.value.length, field.value.length);
      }
    });
  }
  return true;
}

function StepNode({ status }: { status: TaskProgressStatus }) {
  if (status === "completed") {
    return (
      <span
        className="overview-progress__node overview-progress__node--completed"
        aria-hidden="true"
      >
        <Check size={10} />
      </span>
    );
  }
  if (status === "failed") {
    return (
      <span
        className="overview-progress__node overview-progress__node--failed"
        aria-hidden="true"
      >
        <XCircle size={15} />
      </span>
    );
  }
  if (status === "inProgress") {
    return (
      <span
        className="overview-progress__node overview-progress__node--active"
        aria-hidden="true"
      >
        <span className="overview-progress__pulse" />
      </span>
    );
  }
  return (
    <span
      className="overview-progress__node overview-progress__node--pending"
      aria-hidden="true"
    />
  );
}

export function OverviewProgressSection({
  chatId,
  progress,
  onDone,
}: {
  chatId: string;
  progress: TaskProgressSummary;
  onDone: () => void;
}) {
  const listRef = useRef<HTMLOListElement | null>(null);
  const {
    steps,
    completedCount,
    totalCount,
    currentStepNumber,
    allCompleted,
    hasFailed,
  } = progress;

  const onStepKeyDown = useCallback(
    (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
      if (!STEP_NAV_KEYS.has(event.key)) return;
      event.preventDefault();
      const next =
        event.key === "Home"
          ? 0
          : event.key === "End"
            ? steps.length - 1
            : Math.max(
                0,
                Math.min(
                  steps.length - 1,
                  index + (event.key === "ArrowDown" ? 1 : -1),
                ),
              );
      listRef.current
        ?.querySelectorAll<HTMLButtonElement>(".overview-progress__step-btn")
        .item(next)
        ?.focus();
    },
    [steps.length],
  );

  if (steps.length === 0) return null;

  const pct =
    totalCount > 0 ? Math.round((completedCount / totalCount) * 100) : 0;
  const barState = hasFailed ? "failed" : allCompleted ? "done" : "active";
  const activeStep = steps[currentStepNumber - 1];
  const announcement = allCompleted
    ? `All ${totalCount} steps completed`
    : activeStep
      ? `Step ${currentStepNumber} of ${totalCount}: ${activeStep.label}`
      : `${completedCount} of ${totalCount} completed`;

  const handleStepClick = (step: TaskProgressStep) => {
    scrollToTurn(chatId, step.turnId);
    onDone();
  };

  const handleAsk = (step: TaskProgressStep) => {
    askAboutStep(chatId, step.label);
    onDone();
  };

  return (
    <section
      className="overview-progress"
      aria-label="Progress"
      data-progress-state={barState}
    >
      <div className="overview-progress__header">
        <strong className="agent-overview__heading">Progress</strong>
        <span className="overview-progress__count">
          {`${completedCount} of ${totalCount} completed`}
        </span>
      </div>
      <div
        className="overview-progress__bar"
        role="progressbar"
        aria-label="Task progress"
        aria-valuenow={completedCount}
        aria-valuemin={0}
        aria-valuemax={totalCount}
      >
        <span
          className="overview-progress__bar-fill"
          data-state={barState}
          style={{ width: `${pct}%` }}
        />
      </div>
      <span className="sr-only" role="status" aria-live="polite">
        {announcement}
      </span>
      <ol
        ref={listRef}
        className="overview-progress__list"
        aria-label="Task steps"
      >
        {steps.map((step, index) => (
          <li
            key={step.id}
            className="overview-progress__item"
            data-step-status={step.status}
          >
            <button
              type="button"
              className="overview-progress__step-btn"
              aria-current={step.status === "inProgress" ? "step" : undefined}
              title={step.turnId ? `${step.label} — Jump to turn` : step.label}
              onClick={() => handleStepClick(step)}
              onKeyDown={(event) => onStepKeyDown(event, index)}
            >
              <span className="overview-progress__rail" aria-hidden="true">
                <StepNode status={step.status} />
              </span>
              <span className="overview-progress__label">{step.label}</span>
              <span className="sr-only">{`, ${statusCopy[step.status]}`}</span>
            </button>
            <button
              type="button"
              className="overview-progress__ask"
              aria-label={`Ask about step: ${step.label}`}
              title="Ask about step"
              onClick={() => handleAsk(step)}
            >
              <MessageSquare size={12} aria-hidden="true" />
            </button>
          </li>
        ))}
      </ol>
    </section>
  );
}

type PlanItem = Extract<AcpItem, { kind: "plan" }>;

/** Compact clickable Progress summary chip shown in the transcript stream. */
export function PlanSummaryChip({ item }: { item: PlanItem }) {
  const entries = item.payload.entries;
  const total = entries.length;
  if (!total) return null;
  let done = 0;
  let failed = false;
  let active = -1;
  let next = -1;
  entries.forEach((entry, index) => {
    if (entry.state === "completed" || entry.state === "skipped") done += 1;
    else {
      if (next < 0) next = index;
      if (entry.state === "inProgress" && active < 0) active = index;
      if (entry.state === "failed") failed = true;
    }
  });
  const allDone = done === total && !failed;
  const idx = active >= 0 ? active : next >= 0 ? next : total - 1;
  const step = allDone ? "" : entries[idx]?.label.trim() || "";
  const state = failed ? "failed" : allDone ? "completed" : "inProgress";
  const label = allDone
    ? `Progress · ${done} of ${total}`
    : `Step ${idx + 1} of ${total}`;

  return (
    <section
      className="acp-activity acp-plan"
      aria-label="Agent plan"
      data-activity-kind="plan"
      data-activity-state={state}
    >
      <span className="sr-only" role="status" aria-live="off">
        {`${done} of ${total} complete`}
      </span>
      <button
        type="button"
        className="acp-plan__btn"
        data-plan-state={state}
        aria-label={`${label}${step ? `: ${step}` : ""}. View in Overview`}
        onClick={() =>
          window.dispatchEvent(
            new CustomEvent("sage:open-overview", { detail: item.chatId }),
          )
        }
      >
        {allDone ? (
          <span className="acp-plan__done" aria-hidden="true">
            <Check size={11} />
          </span>
        ) : (
          <span className="acp-plan__dot" aria-hidden="true" />
        )}
        <span className="acp-plan__title">{label}</span>
        {step ? (
          <span className="acp-plan__step" title={step}>
            {step}
          </span>
        ) : null}
        <span className="acp-plan__cta" aria-hidden="true">
          View in Overview ›
        </span>
      </button>
    </section>
  );
}
