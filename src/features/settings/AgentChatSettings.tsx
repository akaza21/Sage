import { useId } from "react";
import { useWorkbenchStore } from "../../app/store";
import { useSessionAccessSelection } from "../../app/useSessionAccessSelection";
import { harnessAvailability } from "../chat/harnessAvailability";
import { LazyHarnessNotice } from "../chat/lazyParts";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { SettingsSelectRow } from "./AgentAppearanceSettings";
import type { HarnessNoticePresentation } from "../chat/harnessNoticePresentation";

// Native-only and below the fold, so it stays out of the Settings chunk.
const loadTitleSettings = () => import("./AgentTitleSettings");
const loadNotificationSettings = () => import("./AgentNotificationSettings");
const loadArtifactSettings = () => import("./AgentArtifactSettings");

export function AgentChatSettings({
  presentation,
}: {
  presentation: HarnessNoticePresentation;
}) {
  const titlesHeading = useId();
  const notificationsHeading = useId();
  const artifactsHeading = useId();
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const harnessId = useWorkbenchStore((state) => state.selectedHarnessId);
  const models = useWorkbenchStore((state) => state.models);
  const modelId = useWorkbenchStore((state) => state.selectedModelId);
  const phase = useWorkbenchStore((state) => state.harnessDiscoveryPhase);
  const project = useWorkbenchStore((state) => state.project);
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const selectHarness = useWorkbenchStore((state) => state.selectHarness);
  const selectModel = useWorkbenchStore((state) => state.selectModel);
  const harness = harnesses.find((candidate) => candidate.id === harnessId);
  const access = useSessionAccessSelection(
    harness?.bindingId,
    harness?.accessModes,
  );
  const disabled =
    !project || transitioning || phase === "checking" || phase === "waiting";
  return (
    <>
      <p>
        Harness and model use this window's current workbench selection, not a
        saved app-wide default. Existing chat sessions keep their own
        configuration.
      </p>
      <div className="agent-settings__card">
        <SettingsSelectRow
          title="Current harness"
          description="Choose the harness before choosing one of its discovered models."
          disabled={disabled}
          value={harnessId ?? ""}
          placeholder="Select a harness"
          onChange={(value) => void selectHarness(value)}
        >
          {harnesses.slice(0, 32).map((item) => (
            <option
              key={item.id}
              value={item.id}
              disabled={Boolean(harnessAvailability(item).disabledReason)}
            >
              {item.name}
            </option>
          ))}
        </SettingsSelectRow>
        <SettingsSelectRow
          title="Current model"
          description={
            models.length
              ? "Only models reported by the selected harness are available."
              : "Select an installed harness and complete discovery or sign-in to load models."
          }
          disabled={disabled || phase !== "ready" || !models.length}
          value={modelId ?? ""}
          placeholder="No model selected"
          onChange={selectModel}
        >
          {models.slice(0, 200).map((model) => (
            <option key={model.id} value={model.id}>
              {model.name}
            </option>
          ))}
        </SettingsSelectRow>
        <SettingsSelectRow
          title="Default access"
          description={
            access.reason ??
            "Saved per harness. Applies from your next message with this harness."
          }
          disabled={
            disabled ||
            !access.ready ||
            !harness?.bindingId ||
            !access.candidates.length
          }
          value={access.effective ?? ""}
          placeholder="No supported mode selected"
          onChange={(value) => {
            const mode = access.candidates.find(
              (candidate) => candidate.id === value,
            );
            if (harness?.bindingId && mode)
              access.setMode(harness.bindingId, mode.id);
          }}
        >
          {access.candidates.map((mode) => (
            <option key={mode.id} value={mode.id}>
              {mode.label}
            </option>
          ))}
        </SettingsSelectRow>
      </div>
      <LazyHarnessNotice presentation={presentation} />
      {!project ? (
        <p role="status">Open a project to select a harness and model.</p>
      ) : null}
      <section
        className="settings-surface__group"
        aria-labelledby={titlesHeading}
      >
        <h3 id={titlesHeading}>Thread titles</h3>
        <LazyModuleBoundary
          label="Thread title settings"
          load={loadTitleSettings}
          render={(TitleSettings) => <TitleSettings />}
        />
      </section>
      <section
        className="settings-surface__group"
        aria-labelledby={notificationsHeading}
      >
        <h3 id={notificationsHeading}>Notifications</h3>
        <LazyModuleBoundary
          label="Notification settings"
          load={loadNotificationSettings}
          render={(NotificationSettings) => <NotificationSettings />}
        />
      </section>
      <section
        className="settings-surface__group"
        aria-labelledby={artifactsHeading}
      >
        <h3 id={artifactsHeading}>Artifacts</h3>
        <LazyModuleBoundary
          label="Artifact settings"
          load={loadArtifactSettings}
          render={(ArtifactSettings) => <ArtifactSettings />}
        />
      </section>
    </>
  );
}
