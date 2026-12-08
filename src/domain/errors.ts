import { truncateUtf8 } from "./text";

export type ErrorBoundUnit = "utf16" | "utf8";

export function errorMessage(error: unknown): string {
  return typeof error === "object" && error !== null && "message" in error
    ? String(error.message)
    : String(error);
}

export function boundedError(
  error: unknown,
  maximum: number,
  unit: ErrorBoundUnit,
): string {
  const message = errorMessage(error);
  return unit === "utf16"
    ? message.slice(0, maximum)
    : truncateUtf8(message, maximum);
}

export class FeatureAdapterNotRegisteredError<
  K extends string = string,
> extends Error {
  readonly key: K;

  constructor(key: K) {
    super(`Feature adapter "${key}" was called before registration.`);
    this.name = "FeatureAdapterNotRegisteredError";
    this.key = key;
  }
}
