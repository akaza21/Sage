import {
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { useWorkbenchStore } from "../../../app/store";
import type {
  AcpConfigOption,
  AcpConfigValue,
} from "../../../domain/acp/acpSessionConfig";
import { errorMessage } from "../../../domain/errors";
import {
  harnessUnavailableReason,
  type HarnessDefinition,
} from "../../../domain/harness";
import { useAgentSettingsState } from "../../../shared/state/agentSettingsState";
import { RefreshCw, Search } from "../../../ui/leanIcons";
import { MenuPopover } from "../../../ui/MenuPopover";
import { PickerLogo } from "../../../ui/PickerLogo";
import { refreshHarnessDiscovery } from "../../harness";
import "./composer-model-identities.css";
import type { UnifiedHarnessPickerProps } from "../composer/chatComposerRegionProps";
import {
  useComposerModelChoices,
  type ComposerModelChoice,
  type DraftEffort,
} from "./ComposerEffortControl";
import {
  ChatModelPicker,
  collectStarredEntries,
  ComposerStarredModelsList,
  isVisibleHarness,
  MAX_VISIBLE_MODELS,
  moveHorizontalFocus,
  StarIcon,
  UnifiedEffortSection,
  visibleTabHarnesses,
} from "./ComposerModelPickerParts";

import type { HarnessNoticeDismissal } from "../conversation/useBoundGoalDetails";
import { LazyHarnessNotice } from "../lazyParts";
import { useAllStarredModels } from "./starredModelsStore";

function unavailableSummary(harnesses: readonly HarnessDefinition[]): string {
  const n = (st: string) =>
    harnesses.filter((h) => isVisibleHarness(h) && h.installState === st)
      .length;
  const [u, ni, ins] = [n("unavailable"), n("notInstalled"), n("installing")];
  return [
    u && `${u} harness${u === 1 ? "" : "es"} unavailable`,
    ni && `${ni} not installed`,
    ins && `${ins} installing`,
  ]
    .filter(Boolean)
    .join(" · ");
}

function emptyModelsMessage(h: HarnessDefinition | null): string {
  if (!h) return "No models available for this harness";
  if (h.installState === "unavailable")
    return harnessUnavailableReason(h.unavailableReason, h.name);
  if (h.installState === "notInstalled") return `${h.name} isn't installed`;
  if (h.installState === "installing") return `Installing ${h.name}…`;
  if (h.installState === "detecting") return `Checking ${h.name}…`;
  return h.accountModelDiscovery
    ? `No configured provider models available for ${h.name}`
    : "Models load when the chat starts";
}

interface ComposerModelMenuProps {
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
  unified?: UnifiedHarnessPickerProps;
  onDismiss: () => void;
  onSelect: (modelId: string) => void;
  onSetOption?: (configId: string, value: AcpConfigValue) => Promise<unknown>;
  children?: ReactNode;
}

function UnifiedComposerModelBody(
  p: ComposerModelMenuProps & {
    choices: readonly ComposerModelChoice[];
    unified: UnifiedHarnessPickerProps;
  },
) {
  const { choices, unified: u } = p;
  const [query, setQuery] = useState("");
  const [starredTab, setStarredTab] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const dismissal = useState<HarnessNoticeDismissal[0]>({});
  const listWrapRef = useRef<HTMLDivElement>(null);
  const allStarred = useAllStarredModels();

  const activePhase = useWorkbenchStore((s) =>
    u.selectedHarnessId === s.selectedHarnessId
      ? s.harnessDiscoveryPhase
      : (u.discoveryPhase ?? "ready"),
  );
  const q = query.trim().toLocaleLowerCase();
  const filteredChoices = useMemo(
    () =>
      q
        ? choices.filter((m) =>
            `${m.name} ${m.id} ${m.group ?? ""}`
              .toLocaleLowerCase()
              .includes(q),
          )
        : choices,
    [choices, q],
  );
  const tabs = visibleTabHarnesses(u.harnesses, u.selectedHarness);
  const starredEntries = useMemo(
    () => collectStarredEntries(tabs, u.selectedHarnessId, choices, allStarred),
    [tabs, u.selectedHarnessId, choices, allStarred],
  );
  const filteredStarred = useMemo(
    () =>
      q
        ? starredEntries.filter((e) =>
            `${e.label} ${e.modelId} ${e.harness.name}`
              .toLocaleLowerCase()
              .includes(q),
          )
        : starredEntries,
    [starredEntries, q],
  );
  const showStarredTab = !u.harnessSwitchDisabled && tabs.length > 0;
  const activeStarredView = showStarredTab && starredTab;
  const tabStopId = u.selectedHarnessId ?? tabs[0]?.id;

  return (
    <>
      <div className="composer-unified__harnesses">
        <span
          className="composer-unified__section-label"
          id={`${p.panelId}-harness-label`}
        >
          Harness
        </span>
        {tabs.length > 0 ? (
          <div
            className="composer-unified__tabs"
            role="tablist"
            aria-labelledby={`${p.panelId}-harness-label`}
            onKeyDown={(e) =>
              void moveHorizontalFocus(e, '[role="tab"]:not(:disabled)')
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
                !activeStarredView && harness.id === u.selectedHarnessId;
              const disabledTab =
                u.harnessSwitchDisabled ||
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
                    if (harness.id !== u.selectedHarnessId) {
                      setQuery("");
                      u.onSelectHarness(harness.id);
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

      {u.attention || u.canContinueInNewChat || u.switchingHarness ? (
        <div className="composer-unified__notices">
          {u.switchingHarness && u.selectedHarness ? (
            <p className="composer-unified__summary" role="status">
              Switching to {u.selectedHarness.name} · carries prior context
            </p>
          ) : null}
          {u.attention ? (
            <LazyHarnessNotice
              harness={u.selectedHarness}
              discoveryPhase={activePhase}
              dismissal={dismissal}
            />
          ) : null}
          {u.canContinueInNewChat ? (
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
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "ArrowDown") return;
            const first = listWrapRef.current?.querySelector<HTMLElement>(
              '[role="option"]:not([aria-disabled="true"])',
            );
            if (!first) return;
            e.preventDefault();
            first.focus();
          }}
        />
      </div>

      <div ref={listWrapRef} className="composer-unified__models">
        {activeStarredView ? (
          <ComposerStarredModelsList
            panelId={p.panelId}
            entries={filteredStarred}
            hasAnyStarred={starredEntries.length > 0}
            selectedHarnessId={u.selectedHarnessId}
            selectedModelId={p.selectedId}
            disabled={p.disabled}
            onSelectHarness={u.onSelectHarness}
            onSelectModel={p.onSelect}
            onDismiss={p.onDismiss}
          />
        ) : !choices.length ? (
          u.modelsLoading ? (
            <p className="menu-empty" role="status">
              Loading models…
            </p>
          ) : (
            <p className="menu-empty">
              {emptyModelsMessage(u.selectedHarness)}
            </p>
          )
        ) : !filteredChoices.length ? (
          <p className="menu-empty">No matching models</p>
        ) : (
          <ChatModelPicker
            listboxId={p.panelId}
            bindingId={u.selectedHarness?.bindingId ?? u.selectedHarnessId}
            models={filteredChoices}
            selectedId={p.selectedId}
            disabled={p.disabled}
            onSelect={p.onSelect}
            showTitle={false}
          />
        )}
        {p.contextWindow ? (
          <span className="composer__capacity">{p.contextWindow} context</span>
        ) : null}
      </div>

      <UnifiedEffortSection
        panelId={p.panelId}
        effortOption={p.effortOption}
        draftEffort={p.draftEffort}
        onSetOption={p.onSetOption}
        disabled={(p.effortDisabled ?? p.disabled) || (p.pending ?? false)}
      />

      <div className="composer-unified__footer">
        <div className="composer-unified__footer-row">
          <span className="composer-unified__summary">
            {unavailableSummary(u.harnesses) || "Harnesses"}
          </span>
          <div className="composer-unified__footer-actions">
            <button
              type="button"
              className="composer-unified__footer-action"
              disabled={refreshing || u.harnessSwitchDisabled}
              onClick={() => {
                setRefreshing(true);
                setRefreshError(null);
                void refreshHarnessDiscovery()
                  .catch((cause) => setRefreshError(errorMessage(cause)))
                  .finally(() => setRefreshing(false));
              }}
            >
              <RefreshCw size={12} aria-hidden="true" />
              {refreshing ? "Checking harnesses…" : "Refresh harnesses"}
            </button>
            <button
              type="button"
              className="composer-unified__footer-link"
              onClick={() => {
                useAgentSettingsState.getState().open("Harnesses");
                p.onDismiss();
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

/**
 * The model popover is a dialog: the model list keeps one tab stop on its
 * selected model, and Tab moves on to the thinking-level section below it.
 */
export default function ComposerModelMenu(props: ComposerModelMenuProps) {
  const choices = useComposerModelChoices(props.choices);
  const { unified } = props;
  return (
    <MenuPopover
      open
      onDismiss={props.onDismiss}
      triggerRef={props.triggerRef}
      focusKey={
        unified
          ? "unified"
          : choices
              .slice(0, MAX_VISIBLE_MODELS)
              .map((model) => model.id)
              .join("\0")
      }
      id={`${props.panelId}-popover`}
      role="dialog"
      className={`composer__popover composer__model-menu composer-model-picker${unified ? " composer-unified-picker" : ""}`}
      ariaLabel={unified ? "Harness and model" : "Select model"}
    >
      {unified ? (
        <UnifiedComposerModelBody
          {...props}
          choices={choices}
          unified={unified}
        />
      ) : (
        <>
          {choices.length > 0 ? (
            <ChatModelPicker
              listboxId={props.panelId}
              models={choices}
              selectedId={props.selectedId}
              disabled={props.disabled}
              onSelect={props.onSelect}
            />
          ) : null}
          {props.contextWindow ? (
            <span className="composer__capacity">
              {props.contextWindow} context
            </span>
          ) : null}
          {props.children}
        </>
      )}
    </MenuPopover>
  );
}
