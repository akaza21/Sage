import { lazy, Suspense } from "react";
import {
  featureLoaders,
  type FieldDictationMicSlotProps,
} from "../shared/state/featureAdapters";

const FieldDictationMic = lazy(() => featureLoaders.fieldMic());

export function LazyFieldMic(props: FieldDictationMicSlotProps) {
  if (props.suspended) return null;
  return (
    <Suspense fallback={null}>
      <FieldDictationMic {...props} />
    </Suspense>
  );
}
