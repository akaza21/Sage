export function PickerLogo({ logo, icon }: { logo?: string; icon?: string }) {
  const builtin = `/harness-${icon}.svg`;
  const src = logo ?? builtin;
  return src === builtin ? (
    <svg
      className="harness-icon"
      width={14}
      height={14}
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
      data-harness-icon={icon}
    >
      <use href={`${src}#mark`} />
    </svg>
  ) : (
    <img
      className="harness-icon"
      width={14}
      height={14}
      src={src}
      alt=""
      aria-hidden="true"
      data-harness-icon={icon ?? "generic"}
    />
  );
}
