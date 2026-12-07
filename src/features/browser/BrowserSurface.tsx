import { getBrowserSlice } from "../../app/store";
import {
  lazy,
  Suspense,
  useContext,
  useEffect,
  useRef,
  useState,
  type ComponentType,
} from "react";
import { AgentToolsContext } from "../../shared/state/chatArtifactsStore";
import { useBrowserWorkbench } from "./state/selectors";
import { useBrowserAgentPresence } from "../../app/browser/browserAgentActivityStore";
import type { WorkbenchTab } from "../../domain/workbench";
import {
  browserControl,
  browserFind,
  browserNavigate,
  browserOpenExternal,
  browserPrint,
  browserStatus,
  type BrowserControlAction,
  type BrowserNavigation,
} from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { browserPageIdentity, resolveBrowserAddress } from "./browserAddress";
import { BrowserToolbarPageActions } from "./BrowserAttachmentControls";
import {
  browserErrorMessage,
  subscribeBrowserTab,
  useTabError,
} from "./browserTabEvents";
import { BrowserDownloadsControl } from "./BrowserDownloadsControl";
import { BrowserSitePermissions } from "./BrowserSitePermissions";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import { BrowserClearData } from "./BrowserClearData";
import { BrowserNavigationControls } from "./BrowserNavigationControls";
import { useBrowserZoomController } from "./BrowserZoomControl";
import {
  performBrowserShortcut,
  useBrowserShortcuts,
} from "./browserShortcuts";
import { Notice } from "../../ui/Notice";
import { useBrowserDeviceTrigger } from "./useBrowserScreenshot";
import { useBrowserPlacement } from "./useBrowserPlacement";
import { useBrowserScreenshot } from "./useBrowserScreenshot";
import "./browser.css";
import { useWorkbenchTabs, useOpenProjectId } from "../../app/workbenchReads";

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
const BrowserNewTabPage = lazyComponent(() =>
  import("./BrowserNewTabHistory").then((m) => m.BrowserNewTabPage),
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
  const projectId = useOpenProjectId();
  const tabs = useWorkbenchTabs();
  const chats = tabs.filter((candidate) => candidate.kind === "chat");
  const frame = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLElement>(null);
  const addressField = useRef<HTMLInputElement>(null);
  const findField = useRef<HTMLInputElement>(null);
  const [navigation, setNavigation] = useState<BrowserNavigation | null>(null);
  const [address, setAddress] = useState("");
  const [error, setError] = useTabError(tabId);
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
  const liveSnapshotRef = useRef<((snapshot: string) => void) | null>(null);
  const [attachmentEpoch, setAttachmentEpoch] = useState(0);
  const agentPresence = useBrowserAgentPresence(projectId, tabId);
  const ready = navigation?.loading === false;
  const page = ready ? browserPageIdentity(navigation.url) : null;
  const newTab = ready && navigation.url === "" && !navigation.error;
  const suggestionScope = `${projectId ?? ""}\0${tabId}\0${navigation?.revision ?? ""}`;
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
  }, [tabId, screenshotEpoch, setScreenshotStatus, setError]);
  const coverSnapshot = useBrowserPlacement(
    tabId,
    viewport,
    surface,
    setError,
    historyOpen,
    liveSnapshotRef,
  );
  const zoomPercent = navigation?.zoomPercent ?? 100;
  const [[coverSrc, baseZoom], setCover] = useState<[string | null, number]>([
    null,
    0,
  ]);
  if (coverSrc !== coverSnapshot)
    setCover([coverSnapshot, coverSnapshot ? zoomPercent : 0]);
  const status = navigation?.tabId === tabId ? navigation : null;
  const device = useBrowserDeviceTrigger(tabId, status);
  const patchNav = (patch: Partial<BrowserNavigation>) =>
    setNavigation((c) => (c ? { ...c, ...patch } : c));
  async function runAction(action: () => Promise<void>) {
    try {
      setError(null);
      await action();
    } catch (cause) {
      setError(browserErrorMessage(cause));
    }
  }
  const navigate = () =>
    runAction(async () => {
      setHistoryOpen(false);
      setScreenshotStatus(null);
      screenshotEpoch.current += 1;
      await browserNavigate(tabId, resolveBrowserAddress(address));
      patchNav({ loading: true });
      addressField.current?.blur();
    });
  const control = (action: BrowserControlAction) =>
    runAction(async () => {
      if (action !== "stop") setHistoryOpen(false);
      await browserControl(tabId, action);
      if (action === "stop") patchNav({ loading: false });
    });
  const navigateTo = (url: string) => {
    setHistoryOpen(false);
    void runAction(() => browserNavigate(tabId, url));
  };
  const { setZoom, changeZoom } = useBrowserZoomController(
    tabId,
    zoomPercent,
    liveSnapshotRef,
    (zoomPercent) => patchNav({ zoomPercent }),
    setError,
  );

  const closeFind = () => {
    setFindOpen(false);
    void runAction(() => browserFind(tabId, "stop"));
  };

  const openNewTab = () =>
    void useBrowserWorkbench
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
      zoomPercent,
      newTab: openNewTab,
      closeTab: () => useBrowserWorkbench.getState().closeTab(tabId),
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
          onZoomSet={setZoom}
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
          <BrowserNewTabPage
            scope={suggestionScope}
            onNavigate={navigateTo}
            onNewTab={openNewTab}
            onOpenHistory={() => setHistoryOpen(true)}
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
              style={baseZoom ? { scale: zoomPercent / baseZoom } : undefined}
              alt=""
              draggable={false}
            />
          ) : null}
        </div>
      </div>
    </section>
  );
}

function projectBrowserTabStatus(tabId: string, status: BrowserNavigation) {
  const store = getBrowserSlice();
  const { favicon, url, title, revision, loading, error } = status;
  store.updateBrowserTabFavicon(tabId, favicon, revision);
  if (!loading && !error && url)
    store.updateBrowserTabTitle(tabId, url, title, revision);
}
