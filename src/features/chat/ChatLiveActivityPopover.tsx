import { useState } from "react";
import type { SessionActivity } from "../../domain/acp/acpSessionSurface";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import { controlAcpSession } from "../../services/acpSessionSurface";
import { openBackgroundTaskView } from "../../shared/state/agentPaneViewOpen";
import { openSubagentTab } from "./state/agentArtifactOwnerCurrent";
import { currentContext } from "./acp/projection/useAcpChatActions";
import "./chat-live-activity.css";

export interface RunningSubagentEntry {
  key: string;
  label: string;
  itemId: string;
  agentKey: string;
  owner: AgentArtifactOwner;
}

export function ChatLiveActivityPopover({
  chatId,
  tasks,
  subagents,
  activeGoalObjective,
  readableOutput,
  onClose,
}: {
  chatId: string;
  tasks: readonly SessionActivity[];
  subagents: readonly RunningSubagentEntry[];
  activeGoalObjective: string | null;
  readableOutput: boolean;
  onClose: () => void;
}) {
  const [stopping, setStopping] = useState(false);

  const stopActivity = async (activityKey: string) => {
    const context = currentContext(chatId || undefined);
    const session = context?.page.sessions.find(
      (item) => item.id === context.page.currentSessionId,
    );
    if (!context || !session?.runtimeEpoch || stopping) return;
    setStopping(true);
    try {
      await controlAcpSession({
        ...context.scope,
        projectGeneration: context.commandProjectGeneration,
        sessionId: session.id,
        runtimeEpoch: session.runtimeEpoch,
        control: { kind: "stopActivity", activityKey },
      });
    } catch {
      // Surface updates reflect any failure or completion state.
    } finally {
      setStopping(false);
    }
  };

  return (
    <div
      className="chat-live-activity__popover"
      role="dialog"
      aria-label="Running background activity"
    >
      {tasks.length > 0 ? (
        <div>
          <div className="chat-live-activity__heading">Background Tasks</div>
          <ul className="chat-live-activity__list">
            {tasks.map((task) => (
              <li key={task.key} className="chat-live-activity__row">
                <button
                  type="button"
                  className="chat-live-activity__row-btn"
                  title={task.commandLine ?? task.label}
                  onClick={() => {
                    if (readableOutput) {
                      openBackgroundTaskView(chatId, task.key, task.label);
                      onClose();
                    }
                  }}
                >
                  <span
                    className="chat-live-activity__glyph"
                    aria-hidden="true"
                  >
                    &gt;_
                  </span>
                  <span className="chat-live-activity__label">
                    {task.label}
                  </span>
                </button>
                {task.stoppable ? (
                  <button
                    type="button"
                    className="chat-live-activity__stop"
                    aria-label={`Cancel ${task.label}`}
                    disabled={stopping}
                    onClick={() => void stopActivity(task.key)}
                  >
                    <svg
                      width="13"
                      height="13"
                      viewBox="0 0 16 16"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.5"
                      aria-hidden="true"
                    >
                      <circle cx="8" cy="8" r="6.2" />
                      <rect
                        x="5.7"
                        y="5.7"
                        width="4.6"
                        height="4.6"
                        rx="0.8"
                        fill="currentColor"
                        stroke="none"
                      />
                    </svg>
                  </button>
                ) : null}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {subagents.length > 0 ? (
        <div>
          <div className="chat-live-activity__heading">Running Subagents</div>
          <ul className="chat-live-activity__list">
            {subagents.map((sub) => (
              <li key={sub.key} className="chat-live-activity__row">
                <button
                  type="button"
                  className="chat-live-activity__row-btn"
                  onClick={() => {
                    openSubagentTab({
                      owner: sub.owner,
                      itemId: sub.itemId,
                      agentKey: sub.agentKey,
                      label: sub.label,
                    });
                    onClose();
                  }}
                >
                  <span
                    className="chat-live-activity__dot"
                    aria-hidden="true"
                  />
                  <span className="chat-live-activity__label">{sub.label}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {activeGoalObjective ? (
        <div>
          <div className="chat-live-activity__heading">Active Goal</div>
          <div className="chat-live-activity__row">
            <span className="chat-live-activity__dot" aria-hidden="true" />
            <span
              className="chat-live-activity__label"
              title={activeGoalObjective}
            >
              {activeGoalObjective}
            </span>
          </div>
        </div>
      ) : null}
    </div>
  );
}
