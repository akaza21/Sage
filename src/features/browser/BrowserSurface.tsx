import {
  lazy,
  Suspense,
  useContext,
  useEffect,
  useRef,
  useState,
  type ComponentType,
} from "react";
import { AgentToolsContext } from "../../workbench/AgentToolsProvider";
import { useWorkbenchStore } from "../../app/store";
import { useBrowserAgentPresence } from "../../app/browserAgentActivityStore";
import type { WorkbenchTab } from "../../domain/workbench";
import {
  browserControl,
  browserFind,
  browserNavigate,
  browserOpenExternal,
  browserPrint,
  browserStatus,
  browserZoom,
  type BrowserControlAction,
  type BrowserNavigation,
} from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { browserPageIdentity, resolveBrowserAddress } from "./browserAddress";
import type { BrowserSuggestedSites } from "./browserSuggestions";
import { BrowserToolbarPageActions } from "./BrowserAttachmentControls";
import { browserErrorMessage, subscribeBrowserTab } from "./browserTabEvents";
import { BrowserDownloadsControl } from "./BrowserDownloadsControl";
import { BrowserSitePermissions } from "./BrowserSitePermissions";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { BrowserClearData } from "./BrowserClearData";
import { BrowserNavigationControls } from "./BrowserNavigationControls";
import {
  performBrowserShortcut,
  useBrowserShortcuts,
} from "./browserShortcuts";
import { Notice } from "../../ui/Notice";
import { useBrowserDeviceTrigger } from "./useBrowserDeviceTrigger";
import { useBrowserPlacement } from "./useBrowserPlacement";
import { useBrowserScreenshot } from "./useBrowserScreenshot";
import { projectBrowserTabStatus } from "./browserTabProjection";
import "./browser.css";

const lazyComponent = <P,>(load: () => Promise<ComponentType<P>>) =>
  lazy(() => load().then((defaultExport) => ({ default: defaultExport })));
const ClosedBrowserSurface = lazy(() => import("./ClosedBrowserSurface"));
const BrowserFindControls = lazyComponent(() =>
  import("./BrowserFindControls").then((m) => m.BrowserFindControls),
);
// The device toolbar's state, grips and styles load when it is first shown
// or a tab restores an emulation; the surface keeps only whether it is open.
const BrowserDeviceController = lazyComponent(() =>
  import("./BrowserDeviceController").then((m) => m.BrowserDeviceController),
);
const BrowserNewTab = lazyComponent(() =>
  import("./BrowserNewTab").then((m) => m.BrowserNewTab),
);
const BrowserHistoryPage = lazyComponent(() =>
  import("./BrowserHistoryPage").then((m) => m.BrowserHistoryPage),
);

export { resolveBrowserAddress } from "./browserAddress";

export function BrowserSurface({ tab }: { tab: WorkbenchTab }) {
  if (tab.status === "closed")
    return (
      <Suspense fallback={null}>
        <ClosedBrowserSurface tab={tab} />
      </Suspense>
    );
  return <LiveBrowserSurface tab={tab} />;
}
function LiveBrowserSurface({ tab }: { tab: WorkbenchTab }) {
  const tabId = tab.id;
  const tools = useContext(AgentToolsContext);
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const tabs = useWorkbenchStore((state) => state.tabs);
  const chats = tabs.filter((candidate) => candidate.kind === "chat");
  const frame = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLElement>(null);
  const addressField = useRef<HTMLInputElement>(null);
  const findField = useRef<HTMLInputElement>(null);
  const [navigation, setNavigation] = useState<BrowserNavigation | null>(null);
  const [suggestionResult, setSuggestionResult] = useState<{
    scope: string;
    sites: BrowserSuggestedSites;
  } | null>(null);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  const {
    status: screenshotStatus,
    setStatus: setScreenshotStatus,
    epoch: screenshotEpoch,
    copy: copyScreenshot,
  } = useBrowserScreenshot(tabId, setError);
  const [findOpen, setFindOpen] = useState(false);
  const [downloadsOpen, setDownloadsOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [findText, setFindText] = useState("");
  const [zoomPending, setZoomPending] = useState(false);
  const [attachmentEpoch, setAttachmentEpoch] = useState(0);
  const agentPresence = useBrowserAgentPresence(projectId, tabId);
  const ready = navigation?.loading === false;
  const page = ready ? browserPageIdentity(navigation.url) : null;
  const newTab = ready && navigation.url === "" && !navigation.error;
  const newTabVisible = newTab && !historyOpen;
  const suggestionScope = `${projectId ?? ""}\0${tabId}\0${navigation?.revision ?? ""}`;
  const suggestions =
    suggestionResult?.scope === suggestionScope ? suggestionResult.sites : [];
  if (!newTabVisible && suggestionResult !== null) setSuggestionResult(null);
  useEffect(() => {
    if (!newTabVisible) return;
    let active = true;
    void import("./browserSuggestions")
      .then((module) => (active ? module.browserSuggestions() : []))
      .then((sites) => {
        if (active)
          setSuggestionResult({
            scope: suggestionScope,
            sites,
          });
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [newTabVisible, suggestionScope]);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let latestNavigationRevision = -1n;
    const acceptNavigation = (next: BrowserNavigation, bootstrap = false) => {
      if (!/^(0|[1-9]\d{0,19})$/.test(next.revision)) return;
      const revision = BigInt(next.revision);
      if (
        bootstrap
          ? revision < latestNavigationRevision
          : revision <= latestNavigationRevision
      )
        return;
      latestNavigationRevision = revision;
      if (!bootstrap) {
        screenshotEpoch.current += 1;
        setScreenshotStatus(null);
      }
      setNavigation(next);
      setError(next.error ?? null);
      if (bootstrap || document.activeElement !== addressField.current)
        setAddress(next.url);
      projectBrowserTabStatus(tabId, next);
    };
    const stop = subscribeBrowserTab(
      "browser:navigation",
      tabId,
      acceptNavigation,
      () => browserStatus(tabId),
      setError,
    );
    return () => {
      screenshotEpoch.current += 1;
      stop();
    };
  }, [tabId, screenshotEpoch, setScreenshotStatus]);
  const coverSnapshot = useBrowserPlacement(
    tabId,
    viewport,
    surface,
    setError,
    historyOpen,
  );
  const status = navigation?.tabId === tabId ? navigation : null;
  const device = useBrowserDeviceTrigger(tabId, status);
  const patchNav = (patch: Partial<BrowserNavigation>) =>
    setNavigation((c) => (c ? { ...c, ...patch } : c));
  const runAction = (action: () => Promise<void>) => {
    void pageAction(action);
  };
  function navigate() {
    return pageAction(async () => {
      setHistoryOpen(false);
      setScreenshotStatus(null);
      screenshotEpoch.current += 1;
      const url = resolveBrowserAddress(address);
      await browserNavigate(tabId, url);
      patchNav({ loading: true });
      addressField.current?.blur();
    });
  }
  function control(action: BrowserControlAction) {
    return pageAction(async () => {
      if (action !== "stop") setHistoryOpen(false);
      await browserControl(tabId, action);
      if (action === "stop") patchNav({ loading: false });
    });
  }
  async function pageAction(action: () => Promise<void>) {
    try {
      setError(null);
      await action();
    } catch (cause) {
      setError(browserErrorMessage(cause));
    }
  }
  function navigateTo(url: string) {
    setHistoryOpen(false);
    runAction(() => browserNavigate(tabId, url));
  }
  function changeZoom(delta: number) {
    setZoom(
      Math.max(50, Math.min(300, (navigation?.zoomPercent ?? 100) + delta)),
    );
  }

  function setZoom(percent: number) {
    if (zoomPending) return;
    setZoomPending(true);
    void pageAction(async () => {
      await browserZoom(tabId, percent);
      patchNav({ zoomPercent: percent });
    }).finally(() => setZoomPending(false));
  }

  function closeFind() {
    setFindOpen(false);
    runAction(() => browserFind(tabId, "stop"));
  }

  const openNewTab = () =>
    void useWorkbenchStore
      .getState()
      .openBrowser(undefined, tab.ownerChatId)
      .then((message) => {
        if (message) setError(message);
      });
  // While History shows, Escape closes it rather than stopping the page.
  const stoppable = Boolean(navigation?.loading) && !historyOpen;
  useBrowserShortcuts(surface, tabId, stoppable, (action) =>
    performBrowserShortcut(action, {
      address: addressField.current,
      find: () => findField.current,
      control,
      findOpen: () => setFindOpen(true),
      history: () => setHistoryOpen(true),
      zoom: changeZoom,
      zoomPercent: navigation?.zoomPercent ?? 100,
      newTab: openNewTab,
      closeTab: () => useWorkbenchStore.getState().closeTab(tabId),
    }),
  );

  return (
    <section
      ref={surface}
      aria-label="Browser page"
      className="browser-surface"
    >
      <div className="browser-surface__toolbar">
        <BrowserNavigationControls
          tab={tab}
          navigation={navigation}
          page={page}
          address={address}
          addressField={addressField}
          onAddressChange={setAddress}
          onNavigate={navigate}
          onControl={control}
          onError={setError}
          onFind={() => setFindOpen(true)}
          onPrint={() => runAction(() => browserPrint(tabId))}
          onScreenshot={() => void copyScreenshot(navigation?.revision)}
          onZoom={changeZoom}
          onZoomReset={() => setZoom(100)}
          deviceOpen={device.open}
          onDevice={() => device.setOpen(!device.open)}
          onDownloads={() => setDownloadsOpen(true)}
          onHistory={() => setHistoryOpen(true)}
          onSettings={(target) =>
            useAgentSettingsState
              .getState()
              .open("Browser", tabId, target === "site")
          }
          onCopy={() =>
            runAction(() => navigator.clipboard.writeText(page!.url))
          }
          onExternal={() => runAction(() => browserOpenExternal(tabId))}
          clearDataControl={<BrowserClearData menuItem />}
          downloadsControl={
            <BrowserDownloadsControl
              tabId={tabId}
              open={downloadsOpen}
              onOpenChange={setDownloadsOpen}
            />
          }
          pageControls={(visible) => (
            <BrowserToolbarPageActions
              visible={visible}
              projectId={projectId}
              tabId={tabId}
              ready={Boolean(page)}
              chats={chats}
              pageRevision={navigation?.revision ?? ""}
              operation={agentPresence}
              attachmentEpoch={attachmentEpoch}
              onStopped={() => setAttachmentEpoch((current) => current + 1)}
              onError={setError}
            />
          )}
        />
      </div>
      {device.loaded ? (
        <Suspense
          fallback={
            device.open ? (
              <div className="browser-surface__device-slot" />
            ) : null
          }
        >
          <BrowserDeviceController
            tabId={tabId}
            open={device.open}
            restored={device.restored}
            frame={frame}
            onOpenChange={device.setOpen}
            onError={setError}
          />
        </Suspense>
      ) : null}
      {findOpen ? (
        <Suspense fallback={null}>
          <BrowserFindControls
            findField={findField}
            findText={findText}
            onFindTextChange={setFindText}
            onFind={(action) =>
              runAction(() =>
                browserFind(
                  tabId,
                  action,
                  action === "start" ? findText : undefined,
                ),
              )
            }
            onClose={closeFind}
          />
        </Suspense>
      ) : null}
      {error ? (
        <div className="browser-surface__notice">
          <Notice
            identity={`browser:${tabId}:page`}
            severity="warning"
            message={error}
          />
        </div>
      ) : null}
      {screenshotStatus ? (
        <p className="browser-surface__status" role="status">
          {screenshotStatus}
        </p>
      ) : null}
      <BrowserSitePermissions tabId={tabId} />
      {historyOpen ? (
        <Suspense fallback={<p role="status">Loading history…</p>}>
          <BrowserHistoryPage
            onNavigate={navigateTo}
            onClose={() => {
              setHistoryOpen(false);
              requestAnimationFrame(() => addressField.current?.focus());
            }}
          />
        </Suspense>
      ) : newTab ? (
        <Suspense fallback={<p role="status">Loading new tab…</p>}>
          <BrowserNewTab
            suggestions={suggestions}
            onNavigate={navigateTo}
            onNewTab={openNewTab}
            onTool={tools.launch}
            chatAvailable={tools.chatAvailable}
            terminalAvailable={tools.terminalAvailable}
          />
        </Suspense>
      ) : null}
      <div
        ref={frame}
        className={`browser-surface__frame${newTab || historyOpen ? " browser-surface__frame--new-tab" : ""}`}
      >
        <div ref={viewport} className="browser-surface__viewport">
          {coverSnapshot ? (
            <img
              className="browser-surface__snapshot"
              src={coverSnapshot}
              alt=""
              draggable={false}
            />
          ) : null}
        </div>
      </div>
    </section>
  );
}
