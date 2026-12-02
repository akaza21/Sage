import { invokeNative } from "./nativeInvoke";

export type PinnedAppScope = "global" | "project";
export type PinnedAppAccess = "off" | "readOnly" | "interactive";
export type PinnedAppIconKind = "favicon" | "builtin" | "monogram";
export type PinnedAppLifecycle = "active" | "sleeping" | "cold";

export interface PinnedAppView {
  id: string;
  title: string;
  url: string;
  allowedOrigin: string;
  iconKind: PinnedAppIconKind;
  iconValue: string | null;
  scope: PinnedAppScope;
  projectId: string | null;
  agentAccess: PinnedAppAccess;
  keepAlive: boolean;
  sortOrder: number;
  lastActiveAt: number;
  createdAt: number;
  lifecycleState: PinnedAppLifecycle;
  boundTabId: string | null;
  agentActive: boolean;
}

export interface PinAppInput {
  tabId?: string;
  url?: string;
  title?: string;
  iconKind?: PinnedAppIconKind;
  iconValue?: string;
  scope?: PinnedAppScope;
  projectId?: string;
  agentAccess?: PinnedAppAccess;
  keepAlive?: boolean;
}

export interface UpdatePinnedAppInput {
  appId: string;
  title?: string;
  iconKind?: PinnedAppIconKind;
  iconValue?: string | null;
  scope?: PinnedAppScope;
  projectId?: string | null;
  agentAccess?: PinnedAppAccess;
  keepAlive?: boolean;
}

export interface PinnedAppOpenResult {
  app: PinnedAppView;
  tabId: string;
  created: boolean;
}

export function listPinnedApps(
  projectId?: string | null,
): Promise<PinnedAppView[]> {
  return invokeNative("browser_pinned_apps_list", {
    projectId: projectId ?? null,
  });
}

export function pinBrowserApp(input: PinAppInput): Promise<PinnedAppView> {
  return invokeNative("browser_pinned_app_pin", { input });
}

export function updatePinnedApp(
  input: UpdatePinnedAppInput,
): Promise<PinnedAppView> {
  return invokeNative("browser_pinned_app_update", { input });
}

export function reorderPinnedApps(
  orderedIds: string[],
  projectId?: string | null,
): Promise<PinnedAppView[]> {
  return invokeNative("browser_pinned_app_reorder", {
    orderedIds,
    projectId: projectId ?? null,
  });
}

export function unpinBrowserApp(appId: string): Promise<void> {
  return invokeNative("browser_pinned_app_unpin", { appId });
}

export function openPinnedApp(appId: string): Promise<PinnedAppOpenResult> {
  return invokeNative("browser_pinned_app_open", { appId });
}
