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
import { BrowserMenuPinControl } from "../chat/lazyParts";
import { useAddressText, type BrowserPageIdentity } from "./browserAddressText";
import { BrowserAnnotateControl } from "./BrowserAnnotateControl";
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

export function BrowserNavigationControls({
  tab,
  navigation,
  page,
  address,
  addressField,
  onAddressChange,
  onNavigate,
  onControl,
  onError,
  onFind,
  onPrint,
  onScreenshot,
  onZoom,
  onZoomReset,
  deviceOpen,
  onDevice,
  onDownloads,
  onHistory,
  onSettings,
  onCopy,
  onExternal,
  clearDataControl,
  pageControls,
  downloadsControl,
  onMenuOpenChange,
}: BrowserNavigationProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const loading = Boolean(navigation?.loading);
  const zoom = navigation?.zoomPercent ?? 100;
  const addressText = useAddressText(editing, page, address);
  const overflow = useBrowserToolbarOverflow(menuOpen, pageControls);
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
      onClick={() => onControl(action)}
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
  const zoomButton = (
    label: string,
    text: string,
    disabled: boolean,
    onClick: () => void,
  ) => (
    <button
      type="button"
      role="menuitem"
      aria-label={label}
      disabled={disabled}
      onClick={onClick}
    >
      {text}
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
        onControl={onControl}
        onError={onError}
      />
      <form
        className="browser-surface__address"
        onSubmit={(event) => {
          event.preventDefault();
          onNavigate();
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
          onChange={(event) => onAddressChange(event.target.value)}
          onKeyDown={(event) => {
            if (!consumeEscape(event)) return;
            onAddressChange(navigation?.url ?? "");
            event.currentTarget.blur();
          }}
        />
      </form>
      <div className="browser-surface__right-group" onKeyDown={onMenuKeyDown}>
        {overflow.toolbarActions}
        {downloadsControl}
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
            {menuItem("Find in page", onFind, !page)}
            {menuItem(
              "Print",
              onPrint,
              !page || Boolean(navigation?.printUnavailableReason),
              page
                ? (navigation?.printUnavailableReason ?? undefined)
                : "Open a page to print",
            )}
            {menuItem("Take a screenshot", onScreenshot, !page)}
            {tab && (
              <BrowserMenuPinControl
                tab={tab}
                page={page}
                navigation={navigation}
                menuOpen={menuOpen}
                onRun={run}
              />
            )}
            <div className="browser-surface__menu-zoom">
              <span>Zoom</span>
              {zoomButton("Zoom out", "−", !page || zoom <= 50, () =>
                onZoom(-25),
              )}
              <span>{zoom}%</span>
              {zoomButton("Zoom in", "+", !page || zoom >= 300, () =>
                onZoom(25),
              )}
              {zoomButton("Reset zoom", "↺", !page, onZoomReset)}
            </div>
            {menuItem(
              deviceOpen ? "Hide device toolbar" : "Show device toolbar",
              onDevice,
              !deviceOpen &&
                (!page || Boolean(navigation?.deviceUnavailableReason)),
              page
                ? (navigation?.deviceUnavailableReason ?? undefined)
                : "Open a page to emulate a device",
            )}
          </div>
          <div className="browser-surface__menu-group">
            {menuItem("Downloads", onDownloads, false, undefined, "downloads")}
            {menuItem("History", onHistory)}
            {clearDataControl}
          </div>
          <div className="browser-surface__menu-group">
            {menuItem("Browser settings", () => onSettings("browser"))}
            {menuItem("Site settings", () => onSettings("site"))}
            {page ? (
              <>
                {menuItem("Copy URL", onCopy)}
                {menuItem("Open externally", onExternal)}
              </>
            ) : null}
          </div>
        </div>
      </div>
    </>
  );
}
