import {
  Component,
  Suspense,
  useState,
  type ComponentProps,
  type ComponentType,
  type ReactNode,
} from "react";
import { FeatureAdapterNotRegisteredError } from "../shared/state/featureAdapters";
import { DeferredModuleSurface } from "./LazyModuleBoundary";

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- keyed re-export of components
type AnyComponent = ComponentType<any>;
type Components = Record<string, AnyComponent>;

class PartLoadFailed extends Error {}

class PartLoadBoundary extends Component<
  { fallback: ReactNode; onLoadFailed?: () => void; children: ReactNode },
  { error?: unknown }
> {
  state: { error?: unknown } = {};
  static getDerivedStateFromError(error: unknown) {
    return { error };
  }
  componentDidCatch(error: unknown) {
    if (error instanceof PartLoadFailed) this.props.onLoadFailed?.();
  }
  render() {
    const { error } = this.state;
    if (error === undefined) return this.props.children;
    if (error instanceof PartLoadFailed) return this.props.fallback;
    throw error;
  }
}

export function lazyParts<Chunk extends Components>(
  load: () => Promise<Chunk>,
  unavailable?: Chunk,
) {
  let parts: Partial<
    Record<keyof Chunk, () => Promise<{ default: AnyComponent }>>
  > = {};
  let loaded: Chunk | null = null;
  let pending: Promise<Chunk> | null = null;
  // Mounts that fell back keep their fallback; the next mount loads again.
  let fellBack = false;
  const loadOnce = () =>
    (pending ??= load().then(
      (chunk) => (loaded = chunk),
      (error: unknown) => {
        pending = null;
        if (!unavailable) {
          parts = {};
          throw error;
        }
        fellBack = true;
        return unavailable;
      },
    ));
  function Part<K extends keyof Chunk & string>({
    part: partName,
    fallback = null,
    onLoadFailed,
    ...props
  }: {
    part: K;
    fallback?: ReactNode;
    onLoadFailed?: () => void;
  } & ComponentProps<Chunk[K]>) {
    const part: K = partName;
    const [Ready] = useState<AnyComponent | undefined>(() => {
      if (fellBack) {
        fellBack = false;
        parts = {};
      }
      return loaded?.[part];
    });
    if (Ready) return <Ready {...props} />;
    const loadPart = (parts[part] ??= () =>
      loadOnce().then(
        (chunk) => ({ default: chunk[part]! }),
        (error: unknown) => {
          if (error instanceof FeatureAdapterNotRegisteredError) throw error;
          throw new PartLoadFailed(`The ${part} part failed to load.`, {
            cause: error,
          });
        },
      ));
    return (
      <PartLoadBoundary fallback={fallback} onLoadFailed={onLoadFailed}>
        <Suspense fallback={fallback}>
          <DeferredModuleSurface
            load={loadPart}
            fallback={fallback}
            render={(Surface) => <Surface {...props} />}
          />
        </Suspense>
      </PartLoadBoundary>
    );
  }
  Part.preload = loadOnce;
  return Part;
}
