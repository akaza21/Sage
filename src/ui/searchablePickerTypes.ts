import type { ComponentType } from "react";
import type { HarnessBrand } from "../domain/harness";

export interface SearchablePickerOption {
  id: string;
  label: string;
  subtitle?: string;
  /** Keep a terminal action available while filtering the choices. */
  alwaysVisible?: boolean;
  leadingIcon?: ComponentType<{ size?: number }>;
  separatorBefore?: boolean;
  accessibleLabel?: string;
  triggerLabel?: string;
  disabledReason?: string;
  icon?: HarnessBrand | "generic";
  logo?: string;
}
