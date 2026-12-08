import type { WorkbenchTab } from "../domain/chat";
import { loadBrowserSurface as loadBrowserSurfaceModule } from "../features/browser";
import { loadChatSurface as loadChatSurfaceModule } from "../features/chat";
import { loadDiffSurface as loadDiffSurfaceModule } from "../features/diff";
import {
  loadExplorerSurface as loadExplorerSurfaceModule,
  loadFileSurface,
} from "../features/files";
import { loadOutlineSurface as loadOutlineSurfaceModule } from "../features/outline";
import { loadPreviewSurface as loadPreviewSurfaceModule } from "../features/preview";
import { loadSearchSurface } from "../features/search";
import {
  LazyModuleBoundary,
  preloadLazyModule,
} from "../ui/LazyModuleBoundary";
import type { SidebarView } from "../app/storeTypes";
import {
  registerCanvasSurface,
  registerToolSurface,
  type CanvasSurfaceOptions,
} from "./surfaceRegistry";

const loadExplorerSurface = () => loadExplorerSurfaceModule();
const loadChatSurface = () =>
  loadChatSurfaceModule().then(({ ChatSurface }) => ({
    default: ChatSurface,
  }));
const loadOutlineSurface = () =>
  loadOutlineSurfaceModule().then(({ OutlineSurface }) => ({
    default: OutlineSurface,
  }));
const loadSourceControlView = () =>
  import("./sourceControl/SourceControlView").then(({ SourceControlView }) => ({
    default: SourceControlView,
  }));
const loadPreviewSurface = () =>
  loadPreviewSurfaceModule().then(({ PreviewSurface }) => ({
    default: PreviewSurface,
  }));
const loadDiffSurface = () =>
  loadDiffSurfaceModule().then(({ DiffSurface }) => ({
    default: DiffSurface,
  }));
const loadBrowserSurface = () =>
  loadBrowserSurfaceModule().then(({ BrowserSurface }) => ({
    default: BrowserSurface,
  }));

function LazyToolSurface({
  label,
  load,
}: {
  label: string;
  load: () => Promise<{ default: React.ComponentType }>;
}) {
  return (
    <LazyModuleBoundary
      label={label}
      load={load}
      render={(Surface) => <Surface />}
    />
  );
}

function LazyCanvasSurface({
  tab,
  label,
  load,
  ...options
}: {
  tab: WorkbenchTab;
  label: string;
  load: () => Promise<{
    default: React.ComponentType<{ tab: WorkbenchTab } & CanvasSurfaceOptions>;
  }>;
} & CanvasSurfaceOptions) {
  return (
    <LazyModuleBoundary
      label={label}
      load={load}
      render={(Surface) => <Surface tab={tab} {...options} />}
    />
  );
}

function ChatCanvas({ tab }: { tab: WorkbenchTab }) {
  return (
    <LazyModuleBoundary<{ chatId: string }>
      label="Chat"
      load={loadChatSurface}
      render={(Surface) => <Surface chatId={tab.id} />}
    />
  );
}

const TOOL_LOADERS: Record<
  SidebarView,
  () => Promise<{ default: React.ComponentType }>
> = {
  explorer: loadExplorerSurface,
  search: loadSearchSurface,
  sourceControl: loadSourceControlView,
  preview: loadPreviewSurface,
  outline: loadOutlineSurface,
};

export const preloadToolSurface = (view: SidebarView) =>
  preloadLazyModule(TOOL_LOADERS[view]);

let registered = false;

export function registerWorkbenchSurfaces(): void {
  if (registered) return;
  registerCanvasSurface("chat", ChatCanvas);
  for (const [kind, label, load] of [
    ["diff", "Diff", loadDiffSurface],
    ["file", "File", loadFileSurface],
    ["browser", "Browser", loadBrowserSurface],
  ] as const)
    registerCanvasSurface(kind, (props) => (
      <LazyCanvasSurface {...props} label={label} load={load} />
    ));
  void loadExplorerSurface().catch(() => undefined);
  for (const [id, label] of [
    ["explorer", "Explorer"],
    ["search", "Search"],
    ["sourceControl", "Source Control"],
    ["preview", "Preview"],
    ["outline", "Outline"],
  ] as const)
    registerToolSurface(id, () => (
      <LazyToolSurface label={label} load={TOOL_LOADERS[id]} />
    ));
  registered = true;
}
