import { createElement, memo } from "react";
import type { LucideProps } from "lucide-react";

const PRIMITIVES: Record<string, string> = {
  c: "circle cx cy r",
  l: "line x1 x2 y1 y2",
  r: "rect width height x y rx ry",
  x: "rect x y width height rx ry",
};

function renderIconNode(node: string, key: number) {
  const spec = node[1] === ":" ? PRIMITIVES[node[0]!] : undefined;
  if (!spec) return <path d={node} key={key} />;
  const [tag, ...attrs] = spec.split(" ");
  const props: Record<string, string | number> = { key };
  node
    .slice(2)
    .split(",")
    .forEach((v, i) => {
      props[attrs[i]!] = v;
    });
  return createElement(tag!, props);
}

export function leanIcon(cssClass: string, nodes: string) {
  const list = nodes.split("|");
  return memo(function Icon({
    color = "currentColor",
    size = 24,
    strokeWidth = 2,
    absoluteStrokeWidth = false,
    className,
    children,
    ref,
    ...rest
  }: LucideProps) {
    const hasA11yContent =
      !!children ||
      Object.keys(rest).some((k) => /^(aria-|role$|title$)/.test(k));
    return (
      <svg
        ref={ref}
        xmlns="http://www.w3.org/2000/svg"
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke={color}
        strokeWidth={
          absoluteStrokeWidth
            ? (Number(strokeWidth) * 24) / Number(size)
            : strokeWidth
        }
        strokeLinecap="round"
        strokeLinejoin="round"
        className={`${cssClass}${className ? ` ${className}` : ""}`}
        aria-hidden={hasA11yContent ? undefined : true}
        {...rest}
      >
        {list.map(renderIconNode)}
        {children}
      </svg>
    );
  });
}

export function lucideIcon(spec: string) {
  const i = spec.indexOf("|");
  return leanIcon(`lucide lucide-${spec.slice(0, i)}`, spec.slice(i + 1));
}

export function SageMark({ className }: { className?: string }) {
  return (
    <svg
      className={className}
      width="40"
      height="40"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      focusable="false"
    >
      <use href="/sage-mark.svg#mark" />
    </svg>
  );
}
