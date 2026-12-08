import { lazy, Suspense, type ComponentType, type RefObject } from "react";
import { FeatureAdapterNotRegisteredError } from "../domain/errors";

export interface FieldDictationMicSlotProps {
  text: string;
  onTextChange: (v: string) => void;
  scope: string;
  suspended?: boolean;
  inputRef: RefObject<HTMLInputElement | HTMLTextAreaElement | null>;
  maxBytes?: number;
  singleLine?: boolean;
  copyOnDismiss?: boolean;
}

type FieldMicLoader = () => Promise<{
  default: ComponentType<FieldDictationMicSlotProps>;
}>;

let loadFieldMic: FieldMicLoader = () =>
  Promise.reject(new FeatureAdapterNotRegisteredError("fieldMic"));

export function registerFieldMicLoader(loader: FieldMicLoader): void {
  loadFieldMic = loader;
}

const FieldDictationMic = lazy(() => loadFieldMic());

export function LazyFieldMic(props: FieldDictationMicSlotProps) {
  if (props.suspended) return null;
  return (
    <Suspense fallback={null}>
      <FieldDictationMic {...props} />
    </Suspense>
  );
}
