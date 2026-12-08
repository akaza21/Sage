import { useMemo, useRef, useState, type ReactNode } from "react";
import { useChatWorkbench } from "../state/selectors";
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
import type {
  ComposerModelChoice,
  ComposerModelMenuProps,
} from "../composer/chatComposerRegionProps";
import {
  ChatModelPicker,
  MAX_VISIBLE_MODELS,
  moveHorizontalFocus,
  StarIcon,
  UnifiedEffortSection,
} from "./ComposerModelPickerParts";
import type { HarnessNoticeDismissal } from "../conversation/useBoundGoalDetails";
import { LazyHarnessNotice } from "../lazyParts";

const isVisibleHarness = (h: HarnessDefinition) =>
  h.source !== "development" ||
  import.meta.env.MODE === "test" ||
  import.meta.env.MODE === "ui-fixture";

export function visibleTabHarnesses(
  harnesses: readonly HarnessDefinition[],
  selected: HarnessDefinition | null,
): HarnessDefinition[] {
  const ok = harnesses
    .filter((h) => h.installState === "available" && isVisibleHarness(h))
    .sort((a, b) => a.name.localeCompare(b.name));
  return !selected ||
    !isVisibleHarness(selected) ||
    ok.some((h) => h.id === selected.id)
    ? ok
    : [selected, ...ok];
}

function unavailableSummary(harnesses: readonly HarnessDefinition[]) {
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

function emptyModelsMessage(h: HarnessDefinition | null) {
  if (!h) return "No models available for this harness";
  const { installState: s, name } = h;
  return s === "unavailable"
    ? harnessUnavailableReason(h.unavailableReason, name)
    : s === "notInstalled"
      ? `${name} isn't installed`
      : s === "installing"
        ? `Installing ${name}…`
        : s === "detecting"
          ? `Checking ${name}…`
          : h.accountModelDiscovery
            ? `No configured provider models available for ${name}`
            : "Models load when the chat starts";
}

/**
 * The model popover is a dialog: the model list keeps one tab stop on its
 * selected model, and Tab moves on to the thinking-level section below it.
 */
export default function ComposerModelMenu(props: ComposerModelMenuProps) {
  const {
    triggerRef,
    panelId,
    selectedId,
    contextWindow,
    disabled,
    unified: u,
    onDismiss,
    onSelect,
    children,
  } = props;
  const choices = useMemo(() => {
    const raw =
      "type" in props.choices
        ? props.choices.options.flatMap((e) =>
            "group" in e
              ? e.options.map((c) => ({
                  id: c.value,
                  name: c.name || c.value,
                  group: e.name,
                }))
              : [{ id: e.value, name: e.name || e.value }],
          )
        : (props.choices as readonly ComposerModelChoice[]);
    const concrete = raw.filter(
      (m) =>
        !/^default(\s+\(recommended\))?$/i.test(m.name.trim()) &&
        !(m.id.toLowerCase() === "default" && !m.name.trim()),
    );
    return concrete.length ? concrete : raw;
  }, [props.choices]);
  const [query, setQuery] = useState("");
  const [starredTab, setStarredTab] = useState(false);
  const [refresh, setRefresh] = useState<boolean | string>(false);
  const dismissal = useState<HarnessNoticeDismissal[0]>({});
  const listWrapRef = useRef<HTMLDivElement>(null);
  const activePhase = useChatWorkbench((s) =>
    u
      ? u.selectedHarnessId === s.selectedHarnessId
        ? s.harnessDiscoveryPhase
        : (u.discoveryPhase ?? "ready")
      : "ready",
  );
  const capacity = contextWindow ? (
    <span className="composer__capacity">{contextWindow} context</span>
  ) : null;
  const q = u ? query.trim().toLocaleLowerCase() : "";
  const tabs = u ? visibleTabHarnesses(u.harnesses, u.selectedHarness) : [];
  const activeStarred = !!(
    u &&
    !u.harnessSwitchDisabled &&
    tabs.length &&
    starredTab
  );
  const filtered = q
    ? choices.filter((m) =>
        `${m.name} ${m.id} ${("group" in m ? m.group : "") ?? ""}`
          .toLocaleLowerCase()
          .includes(q),
      )
    : choices;
  const picker = (
    <ChatModelPicker
      listboxId={panelId}
      bindingId={
        u ? (u.selectedHarness?.bindingId ?? u.selectedHarnessId) : undefined
      }
      models={activeStarred ? choices : filtered}
      selectedId={selectedId}
      disabled={disabled}
      onSelect={onSelect}
      showTitle={!u}
      starred={
        u && activeStarred ? { tabs, query: q, u, onDismiss } : undefined
      }
    />
  );

  let body: ReactNode;
  if (!u) {
    body = (
      <>
        {choices.length > 0 && picker}
        {capacity}
        {children}
      </>
    );
  } else {
    const {
      harnesses,
      selectedHarnessId,
      selectedHarness,
      attention,
      canContinueInNewChat,
      switchingHarness,
      harnessSwitchDisabled,
      modelsLoading,
      onSelectHarness,
    } = u;
    const tabStopId = selectedHarnessId ?? tabs[0]?.id;
    const emptyText = !choices.length
      ? modelsLoading
        ? "Loading models…"
        : emptyModelsMessage(selectedHarness)
      : !filtered.length
        ? "No matching models"
        : null;
    const tabBtn = (
      key: string,
      selected: boolean,
      stop: boolean,
      off: boolean,
      icon: ReactNode,
      label: string,
      onClick: () => void,
    ) => (
      <button
        key={key}
        type="button"
        role="tab"
        aria-selected={selected}
        tabIndex={stop ? 0 : -1}
        disabled={off}
        className="composer-unified__tab"
        onClick={onClick}
      >
        {icon}
        <span className="composer-unified__tab-label">{label}</span>
      </button>
    );

    body = (
      <>
        <div className="composer-unified__harnesses">
          <span
            className="composer-unified__section-label"
            id={`${panelId}-harness-label`}
          >
            Harness
          </span>
          {tabs.length ? (
            <div
              className="composer-unified__tabs"
              role="tablist"
              aria-labelledby={`${panelId}-harness-label`}
              onKeyDown={(e) =>
                void moveHorizontalFocus(e, '[role="tab"]:not(:disabled)')
              }
            >
              {!harnessSwitchDisabled &&
                tabBtn(
                  "__starred__",
                  activeStarred,
                  activeStarred,
                  false,
                  <StarIcon size={13} aria-hidden="true" />,
                  "Starred",
                  () => (setQuery(""), setStarredTab(true)),
                )}
              {tabs.map((h) => {
                const sel = !activeStarred && h.id === selectedHarnessId;
                return tabBtn(
                  h.id,
                  sel,
                  !activeStarred && h.id === tabStopId,
                  harnessSwitchDisabled ||
                    (h.installState !== "available" && !sel),
                  <PickerLogo icon={h.brand ?? "generic"} />,
                  h.name,
                  () => {
                    setStarredTab(false);
                    if (h.id !== selectedHarnessId) {
                      setQuery("");
                      onSelectHarness(h.id);
                    }
                  },
                );
              })}
            </div>
          ) : (
            <p className="menu-empty">No installed harnesses</p>
          )}
        </div>
        {(attention || canContinueInNewChat || switchingHarness) && (
          <div className="composer-unified__notices">
            {switchingHarness && selectedHarness && (
              <p className="composer-unified__summary" role="status">
                Switching to {selectedHarness.name} · carries prior context
              </p>
            )}
            {attention && (
              <LazyHarnessNotice
                harness={selectedHarness}
                discoveryPhase={activePhase}
                dismissal={dismissal}
              />
            )}
            {canContinueInNewChat && (
              <button
                type="button"
                className="button button--compact"
                onClick={() => {
                  const s = useChatWorkbench.getState();
                  void s.openNewChatDraft(
                    s.project?.isInternal ? null : s.project?.id,
                  );
                }}
              >
                Continue in a new chat
              </button>
            )}
          </div>
        )}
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
              if (first) {
                e.preventDefault();
                first.focus();
              }
            }}
          />
        </div>
        <div ref={listWrapRef} className="composer-unified__models">
          {!activeStarred && emptyText ? (
            <p
              className="menu-empty"
              role={modelsLoading && !choices.length ? "status" : undefined}
            >
              {emptyText}
            </p>
          ) : (
            picker
          )}
          {capacity}
        </div>
        <UnifiedEffortSection menu={props} />
        <div className="composer-unified__footer">
          <div className="composer-unified__footer-row">
            <span className="composer-unified__summary">
              {unavailableSummary(harnesses) || "Harnesses"}
            </span>
            <div className="composer-unified__footer-actions">
              <button
                type="button"
                className="composer-unified__footer-action"
                disabled={refresh === true || harnessSwitchDisabled}
                onClick={() => {
                  setRefresh(true);
                  void refreshHarnessDiscovery()
                    .then(() => setRefresh(false))
                    .catch((c) => setRefresh(errorMessage(c)));
                }}
              >
                <RefreshCw size={12} aria-hidden="true" />
                {refresh === true ? "Checking harnesses…" : "Refresh harnesses"}
              </button>
              <button
                type="button"
                className="composer-unified__footer-link"
                onClick={() => (
                  useAgentSettingsState.getState().open("Harnesses"),
                  onDismiss()
                )}
              >
                Manage harnesses
              </button>
            </div>
          </div>
          {typeof refresh === "string" && (
            <p className="composer-unified__footer-error" role="alert">
              {refresh}
            </p>
          )}
        </div>
      </>
    );
  }

  return (
    <MenuPopover
      open
      onDismiss={onDismiss}
      triggerRef={triggerRef}
      focusKey={
        u
          ? "unified"
          : choices
              .slice(0, MAX_VISIBLE_MODELS)
              .map((m) => m.id)
              .join("\0")
      }
      id={`${panelId}-popover`}
      role="dialog"
      className={`composer__popover composer__model-menu composer-model-picker${u ? " composer-unified-picker" : ""}`}
      ariaLabel={u ? "Harness and model" : "Select model"}
    >
      {body}
    </MenuPopover>
  );
}
