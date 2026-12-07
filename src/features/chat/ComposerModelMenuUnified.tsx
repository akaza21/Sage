import { useMemo, useRef, useState } from "react";
import { useChatEffortDraft } from "../../app/chatEffortDraft";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpConfigOption,
  AcpConfigValue,
} from "../../domain/acpSessionConfig";
import { errorMessage } from "../../domain/errors";
import { capitalizeLabel } from "../../domain/text";
import { PickerLogo } from "../../ui/PickerLogo";
import { RefreshCw, Search } from "../../ui/leanIcons";
import { refreshHarnessDiscovery } from "../harness/refreshHarnessDiscovery";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { ChatModelPicker, type ComposerModelChoice } from "./ChatModelPicker";
import {
  ComposerStarredModelsList,
  StarIcon,
} from "./ComposerStarredModelsList";
import type { DraftEffort } from "./DraftEffortControl";
import type { HarnessNoticeDismissal } from "./harnessNoticePresentation";
import { LazyHarnessNotice } from "./lazyParts";
import { useAllStarredModels } from "./starredModelsStore";
import type { UnifiedHarnessPickerProps } from "./chatComposerRegionProps";
import {
  collectStarredEntries,
  emptyModelsMessage,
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
  panelId,
  choices,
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
  panelId: string;
  choices: readonly ComposerModelChoice[];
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
  const [starredTab, setStarredTab] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const dismissal = useState<HarnessNoticeDismissal[0]>({});
  const listWrapRef = useRef<HTMLDivElement>(null);
  const storedDraft = useChatEffortDraft((state) => state.draft);
  const allStarred = useAllStarredModels();

  const {
    harnesses,
    selectedHarnessId,
    selectedHarness,
    harnessSwitchDisabled,
  } = unified;
  const activePhase = useWorkbenchStore((state) =>
    selectedHarnessId === state.selectedHarnessId
      ? state.harnessDiscoveryPhase
      : (unified.discoveryPhase ?? "ready"),
  );
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const filteredChoices = useMemo(
    () =>
      normalizedQuery
        ? choices.filter((m) =>
            `${m.name} ${m.id} ${m.group ?? ""}`
              .toLocaleLowerCase()
              .includes(normalizedQuery),
          )
        : choices,
    [choices, normalizedQuery],
  );

  const tabs = visibleTabHarnesses(harnesses, selectedHarness);
  const starredEntries = useMemo(
    () => collectStarredEntries(tabs, selectedHarnessId, choices, allStarred),
    [tabs, selectedHarnessId, choices, allStarred],
  );
  const filteredStarred = useMemo(
    () =>
      normalizedQuery
        ? starredEntries.filter((entry) =>
            `${entry.label} ${entry.modelId} ${entry.harness.name}`
              .toLocaleLowerCase()
              .includes(normalizedQuery),
          )
        : starredEntries,
    [starredEntries, normalizedQuery],
  );
  const showStarredTab = !harnessSwitchDisabled && tabs.length > 0;
  const activeStarredView = showStarredTab && starredTab;
  const summary = unavailableSummary(harnesses);
  const effort = resolveEffortControls({
    effortOption,
    draftEffort,
    storedDraft,
    disabled: effortDisabled || pending,
    onSetOption,
  });

  const handleRefresh = () => {
    setRefreshing(true);
    setRefreshError(null);
    void refreshHarnessDiscovery()
      .catch((cause) => setRefreshError(errorMessage(cause)))
      .finally(() => setRefreshing(false));
  };

  const tabStopId = selectedHarnessId ?? tabs[0]?.id;

  return (
    <>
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
            {showStarredTab ? (
              <button
                type="button"
                role="tab"
                aria-selected={activeStarredView}
                tabIndex={activeStarredView ? 0 : -1}
                className="composer-unified__tab"
                onClick={() => {
                  setQuery("");
                  setStarredTab(true);
                }}
              >
                <StarIcon size={13} aria-hidden="true" />
                <span className="composer-unified__tab-label">Starred</span>
              </button>
            ) : null}
            {tabs.map((harness) => {
              const selected =
                !activeStarredView && harness.id === selectedHarnessId;
              const disabledTab =
                harnessSwitchDisabled ||
                (harness.installState !== "available" && !selected);
              return (
                <button
                  key={harness.id}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  tabIndex={
                    !activeStarredView && harness.id === tabStopId ? 0 : -1
                  }
                  disabled={disabledTab}
                  className="composer-unified__tab"
                  onClick={() => {
                    setStarredTab(false);
                    if (harness.id !== selectedHarnessId) {
                      setQuery("");
                      unified.onSelectHarness(harness.id);
                    }
                  }}
                >
                  <PickerLogo icon={harness.brand ?? "generic"} />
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

      {unified.attention ||
      unified.canContinueInNewChat ||
      unified.switchingHarness ? (
        <div className="composer-unified__notices">
          {unified.switchingHarness && selectedHarness ? (
            <p className="composer-unified__summary" role="status">
              Switching to {selectedHarness.name} · carries prior context
            </p>
          ) : null}
          {unified.attention ? (
            <LazyHarnessNotice
              harness={selectedHarness}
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
        {activeStarredView ? (
          <ComposerStarredModelsList
            panelId={panelId}
            entries={filteredStarred}
            hasAnyStarred={starredEntries.length > 0}
            selectedHarnessId={selectedHarnessId}
            selectedModelId={selectedId}
            disabled={disabled}
            onSelectHarness={unified.onSelectHarness}
            onSelectModel={onSelect}
            onDismiss={onDismiss}
          />
        ) : !choices.length ? (
          unified.modelsLoading ? (
            <p className="menu-empty" role="status">
              Loading models…
            </p>
          ) : (
            <p className="menu-empty">{emptyModelsMessage(selectedHarness)}</p>
          )
        ) : !filteredChoices.length ? (
          <p className="menu-empty">No matching models</p>
        ) : (
          <ChatModelPicker
            listboxId={panelId}
            bindingId={selectedHarness?.bindingId ?? selectedHarnessId}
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
    </>
  );
}
