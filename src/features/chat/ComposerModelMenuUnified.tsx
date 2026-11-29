import { useMemo, useRef, useState, type RefObject } from "react";
import { useChatEffortDraft } from "../../app/chatEffortDraft";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpConfigOption,
  AcpConfigValue,
} from "../../domain/acpSessionConfig";
import { errorMessage } from "../../domain/errors";
import { capitalizeLabel } from "../../domain/text";
import { MenuPopover } from "../../ui/MenuPopover";
import { PickerLogo } from "../../ui/PickerLogo";
import { RefreshCw, Search } from "../../ui/leanIcons";
import { refreshHarnessDiscovery } from "../harness/refreshHarnessDiscovery";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { ChatModelPicker, type ComposerModelChoice } from "./ChatModelPicker";
import type { DraftEffort } from "./DraftEffortControl";
import type { HarnessNoticeDismissal } from "./harnessNoticePresentation";
import { LazyHarnessNotice } from "./lazyParts";
import { useComposerModelChoices } from "./useComposerModelChoices";
import type { UnifiedHarnessPickerProps } from "./ComposerModelControls";
import {
  moveHorizontalFocus,
  resolveEffortControls,
  unavailableSummary,
  visibleTabHarnesses,
} from "./ComposerModelMenuUnifiedParts";

/**
 * Unified composer picker: select harness first, filter/pick from its derived
 * models, adjust model-supported thinking effort inline, or manage harnesses.
 */
export default function ComposerModelMenuUnified({
  triggerRef,
  panelId,
  choices: source,
  selectedId,
  contextWindow,
  disabled,
  effortDisabled = disabled,
  pending = false,
  effortOption,
  draftEffort,
  unified,
  onDismiss,
  onSelect,
  onSetOption,
}: {
  triggerRef: RefObject<HTMLButtonElement | null>;
  panelId: string;
  choices:
    | readonly ComposerModelChoice[]
    | Extract<AcpConfigOption, { type: "select" }>;
  selectedId: string | null;
  contextWindow?: string | null;
  disabled: boolean;
  effortDisabled?: boolean;
  pending?: boolean;
  effortOption?: AcpConfigOption;
  draftEffort?: DraftEffort;
  unified: UnifiedHarnessPickerProps;
  onDismiss: () => void;
  onSelect: (modelId: string) => void;
  onSetOption?: (configId: string, value: AcpConfigValue) => Promise<unknown>;
}) {
  const [query, setQuery] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const dismissal = useState<HarnessNoticeDismissal[0]>({});
  const listWrapRef = useRef<HTMLDivElement>(null);
  const storedDraft = useChatEffortDraft((state) => state.draft);

  const activePhase = useWorkbenchStore((state) =>
    unified.selectedHarnessId === state.selectedHarnessId
      ? state.harnessDiscoveryPhase
      : (unified.discoveryPhase ?? "ready"),
  );
  const choices = useComposerModelChoices(source);
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const filteredChoices = useMemo(
    () =>
      normalizedQuery
        ? choices.filter((model) =>
            `${model.name} ${model.id} ${"group" in model && model.group ? model.group : ""}`
              .toLocaleLowerCase()
              .includes(normalizedQuery),
          )
        : choices,
    [choices, normalizedQuery],
  );

  const tabs = visibleTabHarnesses(unified.harnesses, unified.selectedHarness);
  const summary = unavailableSummary(unified.harnesses);
  const effort = resolveEffortControls({
    effortOption,
    draftEffort,
    storedDraft,
    disabled: effortDisabled || pending,
    onSetOption,
  });

  const handleRefresh = async () => {
    setRefreshing(true);
    setRefreshError(null);
    try {
      await refreshHarnessDiscovery();
    } catch (cause) {
      setRefreshError(errorMessage(cause));
    } finally {
      setRefreshing(false);
    }
  };

  const tabStopId = unified.selectedHarnessId ?? tabs[0]?.id ?? null;

  return (
    <MenuPopover
      open
      onDismiss={onDismiss}
      triggerRef={triggerRef}
      focusKey="unified"
      id={panelId + "-popover"}
      role="dialog"
      className="composer__popover composer__model-menu composer-model-picker composer-unified-picker"
      ariaLabel="Harness and model"
    >
      <div className="composer-unified__harnesses">
        <span
          className="composer-unified__section-label"
          id={`${panelId}-harness-label`}
        >
          Harness
        </span>
        {tabs.length > 0 ? (
          <div
            className="composer-unified__tabs"
            role="tablist"
            aria-labelledby={`${panelId}-harness-label`}
            onKeyDown={(event) =>
              void moveHorizontalFocus(event, '[role="tab"]:not(:disabled)')
            }
          >
            {tabs.map((harness) => {
              const selected = harness.id === unified.selectedHarnessId;
              const disabledTab =
                unified.harnessSwitchDisabled ||
                (harness.installState !== "available" && !selected);
              const icon = harness.brand ?? "generic";
              return (
                <button
                  key={harness.id}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  tabIndex={harness.id === tabStopId ? 0 : -1}
                  disabled={disabledTab}
                  className="composer-unified__tab"
                  onClick={() => {
                    if (
                      harness.id !== unified.selectedHarnessId &&
                      !disabledTab
                    ) {
                      setQuery("");
                      unified.onSelectHarness(harness.id);
                    }
                  }}
                >
                  <PickerLogo icon={icon} />
                  <span className="composer-unified__tab-label">
                    {harness.name}
                  </span>
                </button>
              );
            })}
          </div>
        ) : (
          <p className="menu-empty">No installed harnesses</p>
        )}
      </div>

      {unified.attention || unified.canContinueInNewChat ? (
        <div className="composer-unified__notices">
          {unified.attention ? (
            <LazyHarnessNotice
              harness={unified.selectedHarness}
              discoveryPhase={activePhase}
              dismissal={dismissal}
            />
          ) : null}
          {unified.canContinueInNewChat ? (
            <button
              type="button"
              className="button button--compact"
              onClick={() => {
                const state = useWorkbenchStore.getState();
                void state.openNewChatDraft(
                  state.project?.isInternal ? null : state.project?.id,
                );
              }}
            >
              Continue in a new chat
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="composer-unified__search">
        <Search
          className="composer-unified__search-icon"
          size={14}
          aria-hidden="true"
        />
        <input
          type="text"
          className="composer-unified__search-input"
          aria-label="Filter models"
          placeholder="Filter models…"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") {
              const first = listWrapRef.current?.querySelector<HTMLElement>(
                '[role="option"]:not([aria-disabled="true"])',
              );
              if (first) {
                event.preventDefault();
                first.focus();
              }
            }
          }}
        />
      </div>

      <div ref={listWrapRef} className="composer-unified__models">
        {unified.modelsLoading && choices.length === 0 ? (
          <p className="menu-empty" role="status">
            Loading models…
          </p>
        ) : choices.length === 0 ? (
          <p className="menu-empty">No models available for this harness</p>
        ) : filteredChoices.length === 0 ? (
          <p className="menu-empty">No matching models</p>
        ) : (
          <ChatModelPicker
            listboxId={panelId}
            models={filteredChoices}
            selectedId={selectedId}
            disabled={disabled}
            onSelect={onSelect}
            showTitle={false}
          />
        )}
        {contextWindow ? (
          <span className="composer__capacity">{contextWindow} context</span>
        ) : null}
      </div>

      {effort.choices.length > 0 ? (
        <div className="composer-unified__effort">
          <span
            className="composer-unified__effort-label"
            id={`${panelId}-effort-label`}
          >
            Thinking effort
          </span>
          <div
            className="composer-unified__effort-pills"
            role="radiogroup"
            aria-labelledby={`${panelId}-effort-label`}
            onKeyDown={(event) => {
              const next = moveHorizontalFocus(
                event,
                '[role="radio"]:not(:disabled)',
                true,
              );
              const val = next?.dataset.effortValue;
              if (val) effort.onPick(val);
            }}
          >
            {effort.choices.map((choice) => {
              const checked = choice.value === effort.currentValue;
              return (
                <button
                  key={choice.value}
                  type="button"
                  role="radio"
                  aria-checked={checked}
                  data-effort-value={choice.value}
                  tabIndex={checked ? 0 : -1}
                  disabled={effortDisabled || pending}
                  className="composer-unified__effort-pill"
                  onClick={() => effort.onPick(choice.value)}
                >
                  {capitalizeLabel(choice.name)}
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      <div className="composer-unified__footer">
        <div className="composer-unified__footer-row">
          <span className="composer-unified__summary">
            {summary || "Harnesses"}
          </span>
          <div className="composer-unified__footer-actions">
            <button
              type="button"
              className="composer-unified__footer-action"
              disabled={refreshing || unified.harnessSwitchDisabled}
              onClick={() => void handleRefresh()}
            >
              <RefreshCw size={12} aria-hidden="true" />
              {refreshing ? "Checking harnesses…" : "Refresh harnesses"}
            </button>
            <button
              type="button"
              className="composer-unified__footer-link"
              onClick={() => {
                useAgentSettingsState.getState().open("Harnesses");
                onDismiss();
              }}
            >
              Manage harnesses
            </button>
          </div>
        </div>
        {refreshError ? (
          <p className="composer-unified__footer-error" role="alert">
            {refreshError}
          </p>
        ) : null}
      </div>
    </MenuPopover>
  );
}
