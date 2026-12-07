import type { BrowserPageIdentity } from "./browserAddress";
import { useShowFullUrl } from "./browserPreferencesStore";
import { ArrowLeft, ArrowRight, Ellipsis, Lock, X } from "../../ui/leanIcons";
import { RotateCw } from "../../ui/leanIconNodesLazy";

import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type RefObject,
} from "react";

import type {
  BrowserControlAction,
  BrowserNavigation,
} from "../../ports/nativeBrowserPort";
import type { WorkbenchTab } from "../../domain/workbench";
import { WorkbenchBrowserMenuPinControl } from "../../shared/state/workbenchSlots";
import { BrowserAnnotateControl } from "./BrowserAnnotateControl";
import { BrowserZoomMenuRow } from "./BrowserZoomControl";
import {
  browserMenuKeyDown,
  consumeEscape,
  useDismissOnOutsidePointer,
} from "./browserPopover";
import { useBrowserToolbarOverflow } from "./useBrowserToolbarOverflow";
import { useNativePageLayer } from "../../ui/nativePageLayers";

export interface BrowserNavigationProps {
  tab?: WorkbenchTab;
  navigation: BrowserNavigation | null;
  page: BrowserPageIdentity | null;
  address: string;
  addressField: RefObject<HTMLInputElement | null>;
  onAddressChange: (value: string) => void;
  onNavigate: () => void;
  onControl: (action: BrowserControlAction) => void;
  onError: (message: string) => void;
  onFind: () => void;
  onPrint: () => void;
  onScreenshot: () => void;
  onZoom: (delta: number) => void;
  onZoomSet?: (percent: number) => void;
  onZoomReset: () => void;
  deviceOpen: boolean;
  onDevice: () => void;
  onDownloads: () => void;
  onHistory: () => void;
  onSettings: (target: "browser" | "site") => void;
  onCopy: () => void;
  onExternal: () => void;
  clearDataControl: ReactNode;
  pageControls?: (visible: boolean) => ReactNode;
  downloadsControl?: ReactNode;
  onMenuOpenChange?: (open: boolean) => void;
}

export function BrowserNavigationControls(p: BrowserNavigationProps) {
  const { navigation, page, addressField, onMenuOpenChange } = p;
  const [menuOpen, setMenuOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const loading = !!navigation?.loading;
  const zoom = navigation?.zoomPercent ?? 100;
  const addressText = useAddressText(editing, page, p.address);
  const overflow = useBrowserToolbarOverflow(menuOpen, p.pageControls);
  useLayoutEffect(() => {
    if (editing) addressField.current?.select();
  }, [editing, addressField]);
  const menuTrigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  useNativePageLayer(menu, { open: menuOpen });
  useDismissOnOutsidePointer(menuOpen, [menu, menuTrigger], setMenuOpen);
  useEffect(() => onMenuOpenChange?.(menuOpen), [menuOpen, onMenuOpenChange]);
  useEffect(() => {
    if (menuOpen)
      menu.current
        ?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')
        ?.focus();
  }, [menuOpen]);
  const run = (action?: () => void) => {
    setMenuOpen(false);
    menuTrigger.current?.focus();
    action?.();
  };
  const navigationButton = (
    label: string,
    action: BrowserControlAction,
    disabled: boolean,
    Icon: typeof ArrowLeft,
  ) => (
    <button
      type="button"
      aria-label={label}
      disabled={disabled}
      onClick={() => p.onControl(action)}
    >
      <Icon size={16} aria-hidden="true" />
    </button>
  );
  const menuItem = (
    label: string,
    action: () => void,
    disabled = false,
    title?: string,
    overflowKey?: string,
  ) => (
    <button
      role="menuitem"
      type="button"
      disabled={disabled}
      title={title}
      data-overflow-control={overflowKey}
      onClick={() => run(action)}
    >
      {label}
    </button>
  );
  const onMenuClickCapture = (event: MouseEvent<HTMLDivElement>) => {
    if (
      event.target instanceof Element &&
      event.target.closest(".browser-clear-data--menu button")
    )
      run();
  };
  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (menuOpen) browserMenuKeyDown(event, menu.current, run);
  };
  return (
    <>
      <div className="browser-surface__nav-group">
        {navigationButton("Back", "back", !navigation?.canGoBack, ArrowLeft)}
        {navigationButton(
          "Forward",
          "forward",
          !navigation?.canGoForward,
          ArrowRight,
        )}
        {navigationButton(
          loading ? "Stop loading" : "Reload",
          loading ? "stop" : "reload",
          !navigation?.url && !loading,
          loading ? X : RotateCw,
        )}
      </div>
      <BrowserAnnotateControl
        navigation={navigation}
        onControl={p.onControl}
        onError={p.onError}
      />
      <form
        className="browser-surface__address"
        onSubmit={(event) => {
          event.preventDefault();
          p.onNavigate();
        }}
      >
        <span
          className="browser-surface__address-security"
          aria-label={
            page
              ? page.transport === "secure"
                ? "Secure connection"
                : "Not secure"
              : "No page"
          }
        >
          {page?.transport === "secure" && <Lock size={14} />}
        </span>
        <input
          ref={addressField}
          aria-label="Address or search"
          placeholder="Search or enter a URL"
          type="text"
          maxLength={32768}
          value={addressText}
          onFocus={() => setEditing(true)}
          onBlur={() => setEditing(false)}
          onChange={(event) => p.onAddressChange(event.target.value)}
          onKeyDown={(event) => {
            if (!consumeEscape(event)) return;
            p.onAddressChange(navigation?.url ?? "");
            event.currentTarget.blur();
          }}
        />
      </form>
      <div className="browser-surface__right-group" onKeyDown={onMenuKeyDown}>
        {overflow.toolbarActions}
        {p.downloadsControl}
        <button
          ref={menuTrigger}
          type="button"
          aria-label="More options"
          aria-expanded={menuOpen}
          onClick={() => setMenuOpen((value) => !value)}
        >
          <Ellipsis size={18} aria-hidden="true" />
        </button>
        {/* Keep the clear-data confirmation mounted after its menu closes. */}
        <div
          hidden={!menuOpen}
          ref={menu}
          className="browser-surface__menu"
          role="menu"
          aria-label="Browser menu"
          onClickCapture={onMenuClickCapture}
        >
          {overflow.menuActions}
          <div className="browser-surface__menu-group">
            {menuItem("Find in page", p.onFind, !page)}
            {menuItem(
              "Print",
              p.onPrint,
              !page || !!navigation?.printUnavailableReason,
              page
                ? (navigation?.printUnavailableReason ?? undefined)
                : "Open a page to print",
            )}
            {menuItem("Take a screenshot", p.onScreenshot, !page)}
            {p.tab && (
              <WorkbenchBrowserMenuPinControl
                tab={p.tab}
                page={page}
                navigation={navigation}
                menuOpen={menuOpen}
                onRun={run}
              />
            )}
            <BrowserZoomMenuRow
              zoom={zoom}
              disabled={!page}
              menuOpen={menuOpen}
              onStep={p.onZoom}
              onSet={(next) =>
                p.onZoomSet ? p.onZoomSet(next) : p.onZoom(next - zoom)
              }
              onReset={p.onZoomReset}
            />
            {menuItem(
              p.deviceOpen ? "Hide device toolbar" : "Show device toolbar",
              p.onDevice,
              !p.deviceOpen && (!page || !!navigation?.deviceUnavailableReason),
              page
                ? (navigation?.deviceUnavailableReason ?? undefined)
                : "Open a page to emulate a device",
            )}
          </div>
          <div className="browser-surface__menu-group">
            {menuItem(
              "Downloads",
              p.onDownloads,
              false,
              undefined,
              "downloads",
            )}
            {menuItem("History", p.onHistory)}
            {p.clearDataControl}
          </div>
          <div className="browser-surface__menu-group">
            {menuItem("Browser settings", () => p.onSettings("browser"))}
            {menuItem("Site settings", () => p.onSettings("site"))}
            {page && (
              <>
                {menuItem("Copy URL", p.onCopy)}
                {menuItem("Open externally", p.onExternal)}
              </>
            )}
          </div>
        </div>
      </div>
    </>
  );
}

/** Kept out of browserAddress.ts, which the tab strips load at startup. */
function useAddressText(
  editing: boolean,
  page: BrowserPageIdentity | null,
  address: string,
): string {
  const showFullUrl = useShowFullUrl();
  if (editing || !page) return address;
  return showFullUrl ? page.url : new URL(page.url).host;
}
