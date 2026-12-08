import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import { ChevronDown, Sparkles } from "../../../ui/leanIcons";
import { PickerLogo } from "../../../ui/PickerLogo";
import type {
  AcpConfigOption,
  AcpConfigValue,
  AcpSessionConfig,
} from "../../../domain/acp/acpSessionConfig";
import {
  flattenChoices,
  selectedConfigChoice,
} from "../../../domain/acp/acpSessionConfigControls";
import { capitalizeLabel } from "../../../domain/text";
import { ComposerMenuLoading } from "../commands/ComposerMenuLoading";
import type {
  ComposerEffortMenuProps,
  ComposerModelChoice,
  DraftEffort,
  UnifiedHarnessPickerProps,
} from "../composer/chatComposerRegionProps";
import {
  preloadChatAccess,
  preloadModelMenu,
} from "../composer/composerLazyParts";

export type { ComposerModelChoice, DraftEffort };

const ModelMenu = lazy(preloadModelMenu);
const EffortMenu = lazy(() =>
  import("./ComposerAccessMenu").then((module) => ({
    default: module.ComposerEffortMenu,
  })),
);
const DraftEffortControl = lazy(() =>
  preloadChatAccess().then((module) => ({
    default: module.DraftEffortControl,
  })),
);

/**
 * A thinking-level option shows as the level beside the model name, and as a
 * section of the model popover where it is changed. The label reports the
 * level it shows so the model chip can describe it.
 */
function ComposerEffortControl({
  mode,
  onLabel,
  ...props
}: ComposerEffortMenuProps & {
  mode: "label" | "panel";
  onLabel?: (label: string | null) => void;
}) {
  const choice = selectedConfigChoice(props.option);
  const label = choice
    ? choice.value.trim().toLowerCase() === "xhigh" ||
      choice.name.trim().toLowerCase() === "xhigh"
      ? "Extra"
      : capitalizeLabel(choice.name)
    : null;
  useLayoutEffect(() => {
    if (mode === "label") onLabel?.(label);
  }, [label, mode, onLabel]);
  if (!label) return null;
  return mode === "label" ? (
    <span className="composer__model-effort">{label}</span>
  ) : (
    <Suspense fallback={null}>
      <EffortMenu {...props} />
    </Suspense>
  );
}

// Without a session model-select option but with a catalog, the unchanged
// choice is the chat's own request (the confirmed model only if it requested
// none), so a harness substitution stays choosable.
export function useComposerModelSelection(
  modelOption: AcpConfigOption | undefined,
  models: readonly ComposerModelChoice[],
  sessionConfig: AcpSessionConfig | null,
  label: string | null,
  requestedId: string | null,
) {
  const sessionModel = sessionConfig?.removed
    ? undefined
    : sessionConfig?.confirmedModel;
  const soleId = models.length === 0 ? sessionModel?.id : undefined;
  const soleName = label ?? sessionModel?.name;
  const catalog = useMemo(
    () => (soleId ? [{ id: soleId, name: soleName ?? soleId }] : models),
    [models, soleId, soleName],
  );
  if (modelOption?.type === "select") {
    const id = modelOption.currentValue;
    return { choices: modelOption, currentId: id, unchangedId: id };
  }
  return {
    choices: catalog,
    currentId: sessionConfig?.confirmedModel?.id ?? requestedId,
    unchangedId: soleId ?? requestedId ?? sessionModel?.id ?? null,
  };
}

/**
 * One trigger shows the model and its thinking level. Its popover lists the
 * harness's models and, when the harness reports levels, the level slider.
 */
export function ComposerModelControls({
  triggerRef,
  panelId,
  open,
  onToggle,
  onDismiss,
  choices,
  selectedId,
  modelLabel,
  effortLabel,
  contextWindow,
  effortOption,
  draftEffort,
  restored,
  notice,
  disabled,
  effortDisabled = disabled,
  pending,
  readOnlyLabel,
  unified,
  onSelectModel,
  onSetOption,
}: {
  triggerRef: RefObject<HTMLButtonElement | null>;
  panelId: string;
  open: boolean;
  onToggle: () => void;
  onDismiss: () => void;
  choices:
    | readonly ComposerModelChoice[]
    | Extract<AcpConfigOption, { type: "select" }>;
  selectedId: string | null;
  modelLabel: string;
  effortLabel: string | null;
  contextWindow: string | null;
  effortOption: AcpConfigOption | undefined;
  draftEffort?: DraftEffort;
  restored?: string;
  notice?: string;
  disabled: boolean;
  effortDisabled?: boolean;
  pending: boolean;
  readOnlyLabel?: boolean;
  unified?: UnifiedHarnessPickerProps;
  onSelectModel: (modelId: string) => void;
  onSetOption: (configId: string, value: AcpConfigValue) => Promise<unknown>;
}) {
  const count =
    "type" in choices ? flattenChoices(choices).length : choices.length;
  const listed = !disabled && count > 0;
  // Callers pass a fresh handler on every render; a stable one lets the menu's
  // memoised options skip re-rendering on each focus or selection change.
  const latestSelect = useRef(onSelectModel);
  useLayoutEffect(() => {
    latestSelect.current = onSelectModel;
  });
  const selectModel = useCallback(
    (modelId: string) => latestSelect.current(modelId),
    [],
  );
  const selectEffort = selectedConfigChoice(effortOption)
    ? (effortOption as Extract<AcpConfigOption, { type: "select" }>)
    : null;
  const draftLevels = !effortOption && draftEffort ? draftEffort : null;
  const levelReachable = !!(selectEffort || draftLevels) && !effortDisabled;
  const openable =
    listed || levelReachable || (!!unified && !unified.harnessSwitchDisabled);
  const [shownLevel, setShownLevel] = useState<string | null>(null);
  const effort = (mode: "label" | "panel") =>
    selectEffort ? (
      <ComposerEffortControl
        mode={mode}
        onLabel={setShownLevel}
        option={selectEffort}
        disabled={effortDisabled}
        pending={pending}
        onSetOption={onSetOption}
      />
    ) : draftLevels ? (
      <Suspense fallback={null}>
        <DraftEffortControl
          Control={ComposerEffortControl}
          mode={mode}
          onLabel={setShownLevel}
          draft={draftLevels}
          disabled={effortDisabled}
          pending={pending}
        />
      </Suspense>
    ) : null;
  const levelText =
    selectEffort || draftLevels ? (shownLevel ?? effortLabel) : effortLabel;
  const harnessName = unified?.selectedHarness?.name;
  const label = /^default \(recommended\)$/i.test(modelLabel.trim())
    ? (harnessName ?? "Model")
    : modelLabel;
  const triggerLabel = !unified
    ? label
    : label === "Model"
      ? (harnessName ?? "Select harness")
      : harnessName && (label === "Default" || label === "Loading…")
        ? `${harnessName} · ${label}`
        : label;
  const modelPart =
    modelLabel !== "Model"
      ? `${modelLabel}${levelText ? `${unified ? " · " : " "}${levelText}` : ""}`
      : unified
        ? levelText
        : null;
  const modelDescription =
    (unified || modelPart
      ? [unified && harnessName, modelPart, restored, notice]
          .filter(Boolean)
          .join(". ")
      : "") || undefined;
  useEffect(() => {
    if (open && !openable) onDismiss();
  }, [openable, onDismiss, open]);
  return (
    <>
      <div className="composer__model-group">
        <button
          ref={triggerRef}
          className={`composer__control-trigger composer__picker-trigger composer__model-trigger${unified ? " composer__unified-trigger" : ""}`}
          type="button"
          aria-label={unified ? "Harness and model" : "Model"}
          aria-description={modelDescription}
          data-selected-id={selectedId ?? undefined}
          data-selected-harness-id={unified?.selectedHarnessId ?? undefined}
          data-tooltip={modelDescription}
          data-readonly-label={(readOnlyLabel && !pending) || undefined}
          data-restored={restored ? true : undefined}
          aria-controls={panelId + "-popover"}
          aria-haspopup="dialog"
          data-effort-control={selectEffort || draftLevels ? true : undefined}
          aria-expanded={open && openable}
          disabled={
            !open && (!openable || (pending && !levelReachable && !unified))
          }
          onPointerEnter={() => void preloadModelMenu().catch(() => undefined)}
          onFocus={() => void preloadModelMenu().catch(() => undefined)}
          onPointerDown={(event) => event.currentTarget.blur()}
          onClick={onToggle}
        >
          {unified ? (
            <PickerLogo icon={unified.selectedHarness?.brand ?? "generic"} />
          ) : (
            <Sparkles
              className="composer__model-icon"
              size={16}
              aria-hidden="true"
            />
          )}
          <span className="composer__model-label">{triggerLabel}</span>
          {unified && levelText ? (
            <span className="composer__pill-sep" aria-hidden="true">
              ·
            </span>
          ) : null}
          {selectEffort || draftLevels ? (
            effort("label")
          ) : effortLabel ? (
            <span className="composer__model-effort">{effortLabel}</span>
          ) : null}
          {unified?.attention ? (
            <span
              className="composer__harness-attention"
              aria-label="Harness status available"
            />
          ) : null}
          <ChevronDown size={12} aria-hidden="true" />
        </button>
        {notice ? (
          <span className="composer__config-notice" role="status">
            {notice}
          </span>
        ) : null}
      </div>
      {open && openable ? (
        <Suspense
          fallback={
            <ComposerMenuLoading
              triggerRef={triggerRef}
              onDismiss={onDismiss}
            />
          }
        >
          <ModelMenu
            triggerRef={triggerRef}
            panelId={panelId}
            choices={choices}
            selectedId={selectedId}
            contextWindow={contextWindow}
            disabled={disabled || pending}
            effortDisabled={effortDisabled}
            pending={pending}
            effortOption={unified ? effortOption : undefined}
            draftEffort={unified ? draftEffort : undefined}
            unified={unified}
            onDismiss={onDismiss}
            onSelect={selectModel}
            onSetOption={unified ? onSetOption : undefined}
          >
            {unified ? undefined : effort("panel")}
          </ModelMenu>
        </Suspense>
      ) : null}
    </>
  );
}
