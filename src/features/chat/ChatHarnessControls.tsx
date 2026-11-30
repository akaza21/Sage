import type { ChatHarnessControlsProps } from "./chatHarnessControlsProps";
import { IconButton } from "../../ui/IconButton";
import { Plus } from "../../ui/leanIcons";

import { useStore } from "zustand";
import {
  cachedHarnessModels,
  harnessModelIdentity,
  harnessModelCache,
} from "../../app/harnessModelCache";
import { ComposerContext } from "./ComposerContext";

import { useWorkbenchStore } from "../../app/store";
import "../../styles/harness-picker.css";
import {
  sessionConfigControls,
  sessionModeActions,
} from "../../domain/acpSessionConfigControls";
import { capitalizeLabel } from "../../domain/text";
import { ComposerAccessControl } from "./ComposerAccessControl";
import { composerOptionLabel } from "./composerChrome";
import { useComposerToolbarFit } from "./useComposerToolbarFit";
import { formatContextWindow } from "./composerModelContext";
import { ComposerOptionsPart } from "./lazyParts";
import { ComposerMenuLoading } from "./ComposerMenuLoading";
import { ComposerModelControls } from "./ComposerModelControls";
import type { DraftEffort } from "./DraftEffortControl";
import { composerModelName } from "./composerModelName";
import { useInheritedComposerModel } from "./inheritedComposerModelState";
import { ProjectScopeChip } from "./LazyProjectScopeChip";
import { usePlanAccess } from "./usePlanAccess";
import { useComposerPopovers } from "./useChatHarnessSelection";
import { useComposerModelSelection } from "./useComposerModelChoices";
import { useConfirmedModelLabel } from "./useConfirmedModelLabel";
import { useMidTurnModelPick } from "./useMidTurnModelPick";

export function ChatHarnessControls({
  modelsPending,
  discoveryPhase,
  draftPickers,
  contextUsage,
  usageRequest,
  accessTarget: { bindingId: accessBindingId, draftChatId, endedPage } = {},
  addActions = {},
  optionsTriggerId,
  availableBinding,
  canPrompt,
  modelLabelScope,
  inheritScope = "",
  sessionHarnessId,
  sessionModelId,
  selectedHarnessId,
  selectedModelId,
  projectName,
  projectReadOnly = false,
  turnBusy,
  modelChangeDuringTurn,
  sessionConfig,
  modePending,
  modeError,
  focused,
  onSetSessionMode,
  onSetSessionConfigOption,
  onSelectHarness,
  onSelectModel,
  onModeRemoved,
}: ChatHarnessControlsProps) {
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const internalProject = useWorkbenchStore(
    (state) => state.project?.isInternal === true,
  );
  const hasProjects = useWorkbenchStore((state) => state.projects.length > 0);
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const {
    active,
    modelId,
    modelTrigger,
    optionsId,
    optionsTrigger: optionsTriggerRef,
    toggle,
    dismiss,
  } = useComposerPopovers(
    projectTransitioning,
    turnBusy,
    modelChangeDuringTurn === true,
  );
  const globalModels = useWorkbenchStore((state) =>
    selectedHarnessId === state.selectedHarnessId ? state.models : null,
  );
  const selectedHarness = harnesses.find(
    (harness) => harness.id === selectedHarnessId,
  );
  const accessHarness = accessBindingId
    ? harnesses.find((harness) => harness.bindingId === accessBindingId)
    : selectedHarness;
  const { planAccess, confirmation } = usePlanAccess({
    harness: accessHarness,
    available: availableBinding,
    draftChatId,
    draftPickers,
    endedPage,
    sessionConfig,
    accessOpen: active === "access",
    openAccess: () => toggle("access"),
  });
  const modelIdentity = harnessModelIdentity(selectedHarness);
  const cachedModels = useStore(harnessModelCache, () =>
    cachedHarnessModels(modelIdentity),
  );
  const globallySelected = globalModels !== null;
  const knownModels = globalModels ?? cachedModels;
  const models = knownModels ?? [];
  // Both unsaved drafts and existing chats without a head draft the choices
  // consumed by the next native start. Only unsaved drafts control them here;
  // existing chats retain the native-bound chat access and effort stores.
  const drafting = !!(draftPickers || draftChatId);
  // Remembered models name the choice while the live listing is asked.
  const modelsLoading =
    drafting && !models.length && (modelsPending || !knownModels);
  // A restored config is passed only for the session the selection continues.
  const sessionOwnsSelection =
    !!sessionConfig?.restored ||
    (sessionHarnessId === selectedHarnessId &&
      sessionModelId === selectedModelId);
  const selectedSessionConfig = sessionOwnsSelection ? sessionConfig : null;
  const configOptions = sessionConfigControls(selectedSessionConfig);
  const findOption = (category: string) =>
    configOptions.find(
      (option) =>
        (option.category ?? option.id).toLocaleLowerCase() === category,
    );
  const modelOption = findOption("model");
  const effortOption = findOption("effort") ?? findOption("thought_level");
  const hasSessionModel = modelOption?.type === "select";
  // Mid-turn picks go through the session config call only.
  const midTurn = useMidTurnModelPick(
    turnBusy,
    modelChangeDuringTurn === true && hasSessionModel,
  );
  const modelLocked = turnBusy && !midTurn.unlocked;
  const setConfigOption = midTurn.track(onSetSessionConfigOption);
  const confirmedModelLabel = useConfirmedModelLabel(
    JSON.stringify([
      projectId,
      modelLabelScope,
      selectedHarnessId,
      selectedModelId,
      sessionModelId,
    ]),
    modelOption,
    models,
    selectedSessionConfig?.confirmedModel,
  );
  const inherited = useInheritedComposerModel(inheritScope);
  const inheriting =
    !confirmedModelLabel &&
    !selectedSessionConfig?.removed &&
    (!inherited?.id || inherited.id === selectedModelId)
      ? inherited
      : undefined;
  const confirmedEffort = selectedSessionConfig?.confirmedEffort;
  const effortName =
    composerOptionLabel(effortOption) ?? confirmedEffort ?? inheriting?.effort;
  const effortLabel = effortName ? capitalizeLabel(effortName) : null;
  const {
    choices: modelChoices,
    currentId: currentModelId,
    unchangedId: unchangedModelId,
  } = useComposerModelSelection(
    modelOption,
    models,
    selectedSessionConfig,
    confirmedModelLabel,
    selectedModelId,
  );
  const currentModel = models.find((model) => model.id === currentModelId);
  const modelLabel = composerModelName(
    confirmedModelLabel ??
      (modelsLoading
        ? "Loading…"
        : (inheriting?.model ??
          (drafting || !sessionOwnsSelection
            ? currentModel
              ? currentModel.name || currentModel.id
              : null
            : null) ??
          "Model")),
  );
  // While the next send starts a session (`draftChatId` is set only then),
  // the levels the harness lists for the selected model can be chosen.
  const draftBinding = selectedHarness?.bindingId;
  const draftLevels = effortOption ? undefined : currentModel?.effortLevels;
  const draftEffort =
    drafting && draftBinding && currentModelId && draftLevels?.length
      ? ({
          chatId: draftChatId,
          bindingId: draftBinding,
          modelId: currentModelId,
          levels: draftLevels,
          value: draftPickers?.effort,
          onChange: draftPickers?.onEffortChange,
        } as DraftEffort)
      : undefined;

  const contextWindow = formatContextWindow(currentModel?.contextWindow);
  const chooseModel = (modelId: string) => {
    if (modelId !== unchangedModelId) {
      if (modelOption?.type === "select")
        void setConfigOption(modelOption.id, { value: modelId });
      else onSelectModel(modelId);
    }
    dismiss();
    modelTrigger.current?.focus();
  };
  const activeDiscoveryPhase = useWorkbenchStore((state) =>
    selectedHarnessId === state.selectedHarnessId
      ? state.harnessDiscoveryPhase
      : (discoveryPhase ?? "ready"),
  );
  const harnessAttention =
    !selectedHarness ||
    (selectedHarness.transport === "acp" &&
      (selectedHarness.installState !== "available" ||
        !selectedHarness.bindingId ||
        (selectedHarness.characterisation ?? "characterised") !==
          "characterised" ||
        !!selectedHarness.update ||
        activeDiscoveryPhase === "error" ||
        (selectedHarness.accountModelDiscovery &&
          activeDiscoveryPhase !== "idle" &&
          activeDiscoveryPhase !== "ready")));
  const modeOptions = sessionModeActions(selectedSessionConfig);
  const otherOptions = sessionConfigControls(selectedSessionConfig, "other");
  const { controls, contextVisible } = useComposerToolbarFit(
    active !== null && active !== "options",
  );
  // A draft picks its project in its location strip, so its "+" offers none.
  const projectAction =
    !draftPickers && ((projectName && hasProjects) || internalProject) ? (
      <ProjectScopeChip
        projectName={projectName ?? "Choose project"}
        variant="menuItem"
        disabled={turnBusy || projectReadOnly}
      />
    ) : undefined;
  // "+" is always the row's first control, as in Codex, so the toolbar keeps
  // the same shape in every chat; it is disabled while it has nothing to offer.
  const hasActions =
    Object.values(addActions).some(Boolean) ||
    planAccess ||
    projectAction ||
    modeOptions.length > 0 ||
    otherOptions.some((option) => option.type !== "unsupported");
  const closeActions = () => {
    dismiss();
    optionsTriggerRef.current?.focus();
  };
  return (
    <>
      {!globallySelected && !knownModels?.length && (
        <ComposerOptionsPart
          part="ListedHarnessModels"
          harness={selectedHarness}
        />
      )}
      <div
        ref={controls}
        className="composer__controls"
        onKeyDown={(event) => {
          if (event.key === "Escape" && active === "options") {
            event.preventDefault();
            dismiss();
          }
        }}
      >
        <IconButton
          ref={optionsTriggerRef}
          id={optionsTriggerId}
          className="pill-button composer__plus"
          aria-label="Composer options"
          title={hasActions ? undefined : "No options for this harness"}
          aria-controls={optionsId}
          aria-haspopup="menu"
          aria-expanded={active === "options"}
          disabled={
            projectTransitioning || (!hasActions && active !== "options")
          }
          onClick={() => toggle("options")}
        >
          <Plus size={16} aria-hidden="true" />
        </IconButton>
        <div className="composer__selector">
          <ComposerModelControls
            triggerRef={modelTrigger}
            panelId={modelId}
            open={active === "model"}
            onToggle={() => toggle("model")}
            onDismiss={dismiss}
            choices={modelChoices}
            selectedId={currentModelId}
            modelLabel={modelLabel}
            effortLabel={confirmedModelLabel || inheriting ? effortLabel : null}
            contextWindow={contextWindow}
            effortOption={effortOption}
            draftEffort={draftEffort}
            restored={selectedSessionConfig?.restored}
            notice={
              midTurn.waiting
                ? "Applies after this turn"
                : selectedSessionConfig?.notice
            }
            disabled={modelLocked || projectTransitioning || !canPrompt}
            effortDisabled={modelLocked || projectTransitioning}
            pending={modePending || modelsLoading}
            readOnlyLabel={
              !projectTransitioning &&
              (!!inheriting ||
                (modelLocked && (hasSessionModel || models.length > 0)))
            }
            unified={{
              harnesses,
              selectedHarnessId,
              selectedHarness: selectedHarness ?? null,
              discoveryPhase,
              attention: harnessAttention,
              canContinueInNewChat: !(draftPickers || availableBinding),
              harnessSwitchDisabled: projectTransitioning || turnBusy,
              modelsLoading,
              onSelectHarness,
            }}
            onSelectModel={chooseModel}
            onSetOption={setConfigOption}
          />
        </div>
        {active === "options" ? (
          <ComposerOptionsPart
            part="ComposerOptionsMenu"
            accessModes={accessHarness?.accessModes}
            fallback={
              <ComposerMenuLoading
                triggerRef={optionsTriggerRef}
                onDismiss={dismiss}
              />
            }
            id={optionsId}
            selectionKey={JSON.stringify([selectedHarnessId, selectedModelId])}
            focused={focused}
            onModeRemoved={onModeRemoved}
            triggerRef={optionsTriggerRef}
            onDismiss={dismiss}
            projectAction={projectAction}
            planAccess={planAccess}
            sessionConfig={selectedSessionConfig}
            pending={modePending}
            disabled={turnBusy || projectTransitioning}
            {...addActions}
            draftPickers={draftPickers}
            harnessName={selectedHarness?.name}
            onClose={closeActions}
            onSetSessionMode={onSetSessionMode}
            onSetSessionConfigOption={onSetSessionConfigOption}
          />
        ) : null}
        {modePending ? (
          <span className="select-control__reason" role="status">
            Changing session settings…
          </span>
        ) : null}
        {modeError ? (
          <span
            className="select-control__reason"
            role="alert"
            title={modeError}
          >
            {modeError}
          </span>
        ) : null}
        {availableBinding && accessHarness?.bindingId ? (
          <ComposerAccessControl
            bindingId={accessHarness.bindingId}
            harnessName={accessHarness.name}
            chatId={draftChatId}
            endedPage={endedPage}
            value={draftPickers?.access}
            onChange={draftPickers?.onAccessChange}
            confirmation={confirmation}
            capabilities={accessHarness.accessModes}
            sessionConfig={sessionConfig}
            disabled={turnBusy || projectTransitioning}
            busy={turnBusy}
            open={active === "access"}
            onToggle={() => toggle("access")}
            onDismiss={dismiss}
          />
        ) : null}
      </div>
      <ComposerContext
        usage={contextUsage ?? null}
        usageRequest={usageRequest}
        visible={contextVisible}
      />
    </>
  );
}
