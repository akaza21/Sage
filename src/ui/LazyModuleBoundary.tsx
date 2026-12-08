import {
  Component,
  Suspense,
  useEffect,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";

export interface LoadingTraceEvent {
  surface: string;
  trigger: string;
  shownAt: number;
  visibleMs: number;
}

let loadingTraceSink: ((event: LoadingTraceEvent) => void) | null = null;
export const registerLoadingTraceSink = (
  sink: ((event: LoadingTraceEvent) => void) | null,
) => {
  loadingTraceSink = sink;
};

export function useLoadingTrace(
  active: boolean,
  surface: string,
  trigger: string,
) {
  useEffect(() => {
    if (!active) return;
    const shownAt = Date.now();
    return () =>
      loadingTraceSink?.({
        surface,
        trigger,
        shownAt,
        visibleMs: Math.max(0, Date.now() - shownAt),
      });
  }, [active, surface, trigger]);
}

const loadingStatus = (label: string) => (
  <p role="status" className="load-delay">
    Loading {label}…
  </p>
);

export function TracedFallback({
  surface,
  trigger = "suspense",
  children,
}: {
  surface: string;
  trigger?: string;
  children?: ReactNode;
}) {
  useLoadingTrace(true, surface, trigger);
  return children ?? loadingStatus(surface);
}

export const preloadLazyModule = (
  load: () => Promise<{ default: unknown }>,
) => {
  const loader = load as unknown as ModuleLoader;
  if (!lazyModules.has(loader)) void loadOnce(loader).catch(() => {});
};

type Module<Props extends object> = { default: ComponentType<Props> };
type ModuleLoader = () => Promise<Module<object>>;
const lazyModules = new WeakMap<ModuleLoader, ComponentType<object>>();
const pendingModules = new WeakMap<ModuleLoader, Promise<Module<object>>>();

function loadOnce(loader: ModuleLoader) {
  const pending = pendingModules.get(loader);
  if (pending) return pending;
  const request = Promise.resolve()
    .then(loader)
    .then((module) => {
      lazyModules.set(loader, module.default);
      return module;
    })
    .finally(() => pendingModules.delete(loader));
  pendingModules.set(loader, request);
  return request;
}

class ModuleLoadErrorBoundary extends Component<
  {
    children: ReactNode;
    label: string;
    onRetry: () => void;
  },
  { error: boolean }
> {
  state = { error: false };

  static getDerivedStateFromError() {
    return { error: true };
  }

  render() {
    if (this.state.error) {
      return (
        <section role="alert" aria-label={`${this.props.label} failed to load`}>
          <p>{this.props.label} could not be loaded.</p>
          <button type="button" onClick={this.props.onRetry}>
            Retry
          </button>
        </section>
      );
    }
    return this.props.children;
  }
}

type ModuleResult = {
  loader: ModuleLoader;
  Surface?: ComponentType<object>;
  error?: unknown;
  failed?: boolean;
};

/** Resolve feature modules directly, avoiding nested Suspense retry throttling. */
export function DeferredModuleSurface<Props extends object>({
  load,
  render,
  fallback,
  label = "Module",
  attempt = 0,
}: {
  load: () => Promise<Module<Props>>;
  render: (Surface: ComponentType<Props>) => ReactNode;
  fallback: ReactNode;
  label?: string;
  attempt?: number;
}) {
  const loader = load as unknown as ModuleLoader;
  const cached = attempt === 0 ? lazyModules.get(loader) : undefined;
  const [result, setResult] = useState<ModuleResult>(() => {
    if (!cached) void loadOnce(loader).catch(() => {});
    return { loader, Surface: cached };
  });
  const current = result.loader === loader ? result : null;
  const Surface = current?.Surface ?? cached;
  useEffect(() => {
    if (Surface || current?.failed) return;
    let active = true;
    void loadOnce(loader).then(
      (module) => active && setResult({ loader, Surface: module.default }),
      (error) => active && setResult({ loader, failed: true, error }),
    );
    return () => {
      active = false;
    };
  }, [loader, attempt, Surface, current?.failed]);
  if (current?.failed) throw current.error;
  useLoadingTrace(!Surface && fallback !== null, label, "lazy-module");
  return Surface ? render(Surface as ComponentType<Props>) : fallback;
}

export function LazyModuleBoundary<Props extends object>({
  load,
  label,
  render,
  fallback = loadingStatus(label),
}: {
  load: () => Promise<Module<Props>>;
  label: string;
  render: (Surface: ComponentType<Props>) => ReactNode;
  fallback?: ReactNode;
}) {
  const [attempt, setAttempt] = useState(0);
  return (
    <ModuleLoadErrorBoundary
      key={attempt}
      label={label}
      onRetry={() => setAttempt((value) => value + 1)}
    >
      <Suspense fallback={fallback}>
        <DeferredModuleSurface
          key={attempt}
          load={load}
          label={label}
          render={render}
          fallback={fallback}
          attempt={attempt}
        />
      </Suspense>
    </ModuleLoadErrorBoundary>
  );
}
