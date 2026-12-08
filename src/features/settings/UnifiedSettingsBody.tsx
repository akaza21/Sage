import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { useEditorSettingsStore } from "../../shared/state/editorSettingsStore";
import {
  SETTINGS_KEYMAP_SCOPES,
  SETTINGS_PAGES,
  matchingSettingsEntryIds,
  pagesWithMatches,
  type SettingsPageId,
} from "../../domain/settingsNavigation";
import {
  LazyModuleBoundary,
  preloadLazyModule,
} from "../../ui/LazyModuleBoundary";
import { whenIdle } from "../../ui/useRetainedElement";
import { Notice } from "../../ui/Notice";
import {
  hasNavigationModifier,
  listIndexForKey,
} from "../../ui/listNavigation";
import { AgentAppearanceSettings } from "./AgentAppearanceSettings";
import { AgentChatSettings } from "./AgentChatSettings";
import type { HarnessNoticePresentation } from "../chat";
import { SettingsHarnessNotices } from "./SettingsHarnessNotices";
import { SettingsBrowserShortcuts } from "./SettingsBrowserShortcuts";
import { SettingsEditorPage } from "./SettingsEditorPage";
import { SettingsKeyboardPage } from "./SettingsKeyboardPage";

type HarnessSettingsView = ComponentType<{
  presentation: HarnessNoticePresentation;
}>;
let HarnessSettings: HarnessSettingsView | null = null;
let harnessRequest: Promise<HarnessSettingsView> | null = null;
const loadHarnessSettings = () =>
  (harnessRequest ??= import("./AgentHarnessSettings").then(
    ({ AgentHarnessSettings }) => (HarnessSettings = AgentHarnessSettings),
    (error: unknown) => {
      harnessRequest = null;
      throw error;
    },
  ));
const loadHarnessModule = () =>
  loadHarnessSettings().then((Surface) => ({ default: Surface }));
const loadVoiceSettings = () => import("./AgentVoiceSettings");
const loadBrowserSettings = () =>
  import("./AgentBrowserSettings").then(({ AgentBrowserSettings }) => ({
    default: AgentBrowserSettings,
  }));
const loadDataSettings = () => import("./AgentArchivedSettings");
const loadResourcesSettings = () => import("./SettingsResourcesPage");
const loadExecution = () => import("./AgentSettingsExecution");

function moveSectionFocus(
  event: KeyboardEvent<HTMLElement>,
  onSelectIndex?: (index: number) => void,
) {
  if (hasNavigationModifier(event)) return;
  const sections = [
    ...event.currentTarget.querySelectorAll<HTMLButtonElement>(
      ".unified-settings__nav-item",
    ),
  ];
  const index = sections.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  const next = listIndexForKey(
    event.key,
    index,
    sections.map(() => false),
    { orientation: "vertical", wrap: true },
  );
  if (next === null) return;
  event.preventDefault();
  sections[next].focus();
  onSelectIndex?.(next);
}

export interface UnifiedSettingsBodyProps {
  activePageId: SettingsPageId;
  onSelectPage: (page: SettingsPageId) => void;
  query: string;
  onQueryChange: (next: string) => void;
  searchInputRef?: RefObject<HTMLInputElement | null>;
  initialFocusRef?: RefObject<HTMLButtonElement | null>;
  chatRuntimeOwned?: boolean;
  /** Render inside the Agent modal shell vs. Editor Settings tab. */
  variant: "modal" | "tab";
}

export function UnifiedSettingsBody({
  activePageId,
  onSelectPage,
  query,
  onQueryChange,
  searchInputRef,
  initialFocusRef,
  chatRuntimeOwned = false,
  variant,
}: UnifiedSettingsBodyProps) {
  const localSearchRef = useRef<HTMLInputElement>(null);
  const inputRef = searchInputRef ?? localSearchRef;
  const pageBodyRef = useRef<HTMLDivElement | null>(null);
  const [initialPage] = useState(activePageId);
  const [harnessReady, setHarnessReady] = useState(Boolean(HarnessSettings));
  const [shownPageId, setShownPageId] = useState(activePageId);
  const deferredFrom = useRef<Element | null>(null);
  if (
    activePageId !== shownPageId &&
    (activePageId !== "harnesses" || HarnessSettings || harnessReady)
  )
    setShownPageId(activePageId);
  useEffect(
    () =>
      whenIdle(() =>
        [
          loadHarnessModule,
          loadVoiceSettings,
          loadBrowserSettings,
          loadDataSettings,
          loadResourcesSettings,
        ].forEach(preloadLazyModule),
      ),
    [],
  );
  useEffect(() => {
    if (activePageId !== "harnesses" || HarnessSettings) return;
    deferredFrom.current = document.activeElement;
    let active = true;
    loadHarnessSettings().then(
      () => active && setHarnessReady(true),
      () => active && setHarnessReady(true),
    );
    return () => {
      active = false;
    };
  }, [activePageId]);
  useLayoutEffect(() => {
    if (shownPageId !== "harnesses" || !deferredFrom.current) return;
    const from = deferredFrom.current;
    deferredFrom.current = null;
    if (document.activeElement !== from) return;
    pageBodyRef.current
      ?.querySelector<HTMLElement>("button, input, select, textarea, a[href]")
      ?.focus();
  }, [shownPageId]);
  const editorStore = useEditorSettingsStore();
  const matchingPageIds = pagesWithMatches(query);
  const visible = matchingSettingsEntryIds(query, shownPageId);
  const activePage =
    SETTINGS_PAGES.find((p) => p.id === shownPageId) ?? SETTINGS_PAGES[0];
  const needsExecution =
    !chatRuntimeOwned &&
    (shownPageId === "harnesses" || shownPageId === "chats");
  const controlsDisabled =
    !editorStore.persistenceReady || editorStore.persistenceClosing;

  useEffect(() => {
    const idle = window.requestIdleCallback ?? window.setTimeout;
    const cancel = window.cancelIdleCallback ?? window.clearTimeout;
    const handle = idle(() => void loadHarnessSettings().catch(() => {}));
    return () => cancel(handle);
  }, []);

  const handleQueryInput = (next: string) => {
    onQueryChange(next);
    const matches = pagesWithMatches(next);
    if (!matches.has(activePageId)) {
      const [first] = matches;
      if (first) onSelectPage(first);
    }
  };

  return (
    <div
      className={`unified-settings unified-settings--${variant}`}
      aria-busy={
        activePageId === "editor" && editorStore.persistencePhase === "loading"
      }
    >
      <nav
        className="unified-settings__nav"
        aria-label={variant === "tab" ? "Settings pages" : "Settings sections"}
        onKeyDown={(event) =>
          moveSectionFocus(
            event,
            variant === "tab"
              ? (nextIndex) => {
                  const target = SETTINGS_PAGES[nextIndex];
                  if (target) onSelectPage(target.id);
                }
              : undefined,
          )
        }
      >
        <h2 className="unified-settings__title">Settings</h2>
        <div
          className="unified-settings__nav-list"
          role={variant === "tab" ? "tablist" : undefined}
          aria-orientation={variant === "tab" ? "vertical" : undefined}
        >
          {SETTINGS_PAGES.map((page) => {
            const selected = page.id === activePageId;
            const matches = matchingPageIds.has(page.id);
            return (
              <button
                key={page.id}
                ref={
                  page.id === initialPage && initialFocusRef
                    ? initialFocusRef
                    : undefined
                }
                type="button"
                role={variant === "tab" ? "tab" : undefined}
                className="unified-settings__nav-item"
                aria-selected={variant === "tab" ? selected : undefined}
                aria-current={selected ? "page" : undefined}
                data-matches={matches ? "true" : "false"}
                onClick={() => onSelectPage(page.id)}
              >
                {page.label}
              </button>
            );
          })}
        </div>
      </nav>

      <div className="unified-settings__main">
        {needsExecution ? (
          <LazyModuleBoundary
            label="Chat execution"
            load={loadExecution}
            fallback={null}
            render={(Execution) => <Execution />}
          />
        ) : null}

        <div className="unified-settings__measure">
          <label className="unified-settings__search">
            <span className="sr-only">Search settings</span>
            <input
              ref={inputRef}
              className="input"
              type="search"
              value={query}
              onChange={(event) => handleQueryInput(event.target.value)}
              placeholder="Search settings"
            />
          </label>

          {shownPageId !== "editor" && shownPageId !== "keyboard" ? (
            <header className="unified-settings__header">
              <h2>{activePage.label}</h2>
              <p>{activePage.description}</p>
            </header>
          ) : null}

          {shownPageId === "editor" && editorStore.persistenceMessage ? (
            <div className="settings-surface__notice">
              <Notice
                identity="settings:editor-persistence"
                severity="warning"
                message={editorStore.persistenceMessage}
                action={
                  editorStore.persistenceClosing
                    ? undefined
                    : { label: "Retry", onClick: editorStore.retryPersistence }
                }
              />
            </div>
          ) : shownPageId === "editor" &&
            editorStore.persistencePhase === "loading" ? (
            <div className="settings-surface__notice">
              <Notice
                identity="settings:editor-persistence:loading"
                severity="info"
                message="Loading editor settings…"
                progress
              />
            </div>
          ) : null}

          <div ref={pageBodyRef}>
            {visible.size === 0 ? (
              <p className="settings-surface__empty" role="status">
                No matching settings.
              </p>
            ) : shownPageId === "appearance" ? (
              <AgentAppearanceSettings />
            ) : shownPageId === "editor" ? (
              <SettingsEditorPage
                visible={visible}
                controlsDisabled={controlsDisabled}
              />
            ) : shownPageId === "keyboard" ? (
              <SettingsKeyboardPage
                scopes={SETTINGS_KEYMAP_SCOPES}
                visible={visible}
              >
                {query.trim() ? null : <SettingsBrowserShortcuts />}
              </SettingsKeyboardPage>
            ) : shownPageId === "harnesses" ? (
              HarnessSettings ? (
                <HarnessSettings presentation={SettingsHarnessNotices} />
              ) : (
                <LazyModuleBoundary
                  label="Harness settings"
                  load={loadHarnessModule}
                  render={(HarnessPage) => (
                    <HarnessPage presentation={SettingsHarnessNotices} />
                  )}
                />
              )
            ) : shownPageId === "chats" ? (
              <AgentChatSettings presentation={SettingsHarnessNotices} />
            ) : shownPageId === "voice" ? (
              <LazyModuleBoundary
                label="Voice settings"
                load={loadVoiceSettings}
                render={(AgentVoiceSettings) => <AgentVoiceSettings />}
              />
            ) : shownPageId === "browser" ? (
              <LazyModuleBoundary
                label="Browser settings"
                load={loadBrowserSettings}
                render={(AgentBrowserSettings) => <AgentBrowserSettings />}
              />
            ) : shownPageId === "passwords" ? (
              <LazyModuleBoundary
                label="Saved passwords"
                load={loadSettingsPasswordsPage}
                render={(SettingsPasswordsPage) => (
                  <SettingsPasswordsPage visible={visible} />
                )}
              />
            ) : shownPageId === "resources" ? (
              <LazyModuleBoundary
                label="Resource monitor"
                load={loadResourcesSettings}
                render={(SettingsResourcesPage) => <SettingsResourcesPage />}
              />
            ) : (
              <LazyModuleBoundary
                label="Data settings"
                load={loadDataSettings}
                render={(DataPage) => <DataPage page="Data" />}
              />
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

const loadSettingsPasswordsPage = () =>
  import("./SettingsPasswordsPage").then(({ SettingsPasswordsPage }) => ({
    default: SettingsPasswordsPage,
  }));
