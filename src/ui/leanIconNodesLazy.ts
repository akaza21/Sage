import { lucideIcon as leanIcon } from "./leanIconCore";

// Icons only lazily loaded parts draw. They are imported from here, never
// through leanIcons, so the startup chunks that hold that barrel skip them.
export const Bot = /* @__PURE__ */ leanIcon("bot", [
  "M12 8V4H8",
  ["rect", { width: "16", height: "12", x: "4", y: "8", rx: "2" }],
  "M2 14h2",
  "M20 14h2",
  "M15 13v2",
  "M9 13v2",
]);
export const Box = /* @__PURE__ */ leanIcon("box", [
  "M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z",
  "m3.3 7 8.7 5 8.7-5",
  "M12 22V12",
]);
export const Brain = /* @__PURE__ */ leanIcon("brain", [
  "M12 18V5",
  "M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4",
  "M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5",
  "M17.997 5.125a4 4 0 0 1 2.526 5.77",
  "M18 18a4 4 0 0 0 2-7.464",
  "M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517",
  "M6 18a4 4 0 0 1-2-7.464",
  "M6.003 5.125a4 4 0 0 0-2.526 5.77",
]);
export const ChevronLeft = /* @__PURE__ */ leanIcon("chevron-left", [
  "m15 18-6-6 6-6",
]);
export const ChevronUp = /* @__PURE__ */ leanIcon("chevron-up", [
  "m18 15-6-6-6 6",
]);
export const CircleDot = /* @__PURE__ */ leanIcon("circle-dot", [
  ["circle", { cx: "12", cy: "12", r: "10" }],
  ["circle", { cx: "12", cy: "12", r: "1" }],
]);
export const Columns2 = /* @__PURE__ */ leanIcon("columns2 lucide-columns-2", [
  ["rect", { width: "18", height: "18", x: "3", y: "3", rx: "2" }],
  "M12 3v18",
]);
export const Download = /* @__PURE__ */ leanIcon("download", [
  "M12 15V3",
  "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4",
  "m7 10 5 5 5-5",
]);
export const FolderInput = /* @__PURE__ */ leanIcon("folder-input", [
  "M2 9V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-1",
  "M2 13h10",
  "m9 16 3-3-3-3",
]);
export const Folders = /* @__PURE__ */ leanIcon("folders", [
  "M20 5a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h2.5a1.5 1.5 0 0 1 1.2.6l.6.8a1.5 1.5 0 0 0 1.2.6z",
  "M3 8.268a2 2 0 0 0-1 1.738V19a2 2 0 0 0 2 2h11a2 2 0 0 0 1.732-1",
]);
export const Globe = /* @__PURE__ */ leanIcon("globe", [
  ["circle", { cx: "12", cy: "12", r: "10" }],
  "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20",
  "M2 12h20",
]);
export const Image = /* @__PURE__ */ leanIcon("image", [
  ["rect", { width: "18", height: "18", x: "3", y: "3", rx: "2", ry: "2" }],
  ["circle", { cx: "9", cy: "9", r: "2" }],
  "m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
]);
export const LayoutGrid = /* @__PURE__ */ leanIcon("layout-grid", [
  ["rect", { width: "7", height: "7", x: "3", y: "3", rx: "1" }],
  ["rect", { width: "7", height: "7", x: "14", y: "3", rx: "1" }],
  ["rect", { width: "7", height: "7", x: "14", y: "14", rx: "1" }],
  ["rect", { width: "7", height: "7", x: "3", y: "14", rx: "1" }],
]);
export const Lightbulb = /* @__PURE__ */ leanIcon("lightbulb", [
  "M15 14c.2-1 .7-1.7 1.5-2.5 1-.9 1.5-2.2 1.5-3.5A6 6 0 0 0 6 8c0 1 .2 2.2 1.5 3.5.7.7 1.3 1.5 1.5 2.5",
  "M9 18h6",
  "M10 22h4",
]);
export const List = /* @__PURE__ */ leanIcon("list", [
  "M3 5h.01",
  "M3 12h.01",
  "M3 19h.01",
  "M8 5h13",
  "M8 12h13",
  "M8 19h13",
]);
export const ListChecks = /* @__PURE__ */ leanIcon("list-checks", [
  "M13 5h8",
  "M13 12h8",
  "M13 19h8",
  "m3 17 2 2 4-4",
  "m3 7 2 2 4-4",
]);
export const ListFilter = /* @__PURE__ */ leanIcon("list-filter", [
  "M2 5h20",
  "M6 12h12",
  "M9 19h6",
]);
export const Lock = /* @__PURE__ */ leanIcon("lock", [
  ["rect", { width: "18", height: "11", x: "3", y: "11", rx: "2", ry: "2" }],
  "M7 11V7a5 5 0 0 1 10 0v4",
]);
export const Maximize2 = /* @__PURE__ */ leanIcon(
  "maximize2 lucide-maximize-2",
  ["M15 3h6v6", "m21 3-7 7", "m3 21 7-7", "M9 21H3v-6"],
);
export const MessageCircleQuestion = /* @__PURE__ */ leanIcon(
  "message-circle-question-mark",
  [
    "M2.992 16.342a2 2 0 0 1 .094 1.167l-1.065 3.29a1 1 0 0 0 1.236 1.168l3.413-.998a2 2 0 0 1 1.099.092 10 10 0 1 0-4.777-4.719",
    "M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3",
    "M12 17h.01",
  ],
);
export const Minus = /* @__PURE__ */ leanIcon("minus", ["M5 12h14"]);
export const Paperclip = /* @__PURE__ */ leanIcon("paperclip", [
  "m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551",
]);
export const PictureInPicture2 = /* @__PURE__ */ leanIcon(
  "picture-in-picture2 lucide-picture-in-picture-2",
  [
    "M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4",
    ["rect", { width: "10", height: "7", x: "12", y: "13", rx: "2" }],
  ],
);
export const Pin = /* @__PURE__ */ leanIcon("pin", [
  "M12 17v5",
  "M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z",
]);
export const PinOff = /* @__PURE__ */ leanIcon("pin-off", [
  "M12 17v5",
  "M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89",
  "m2 2 20 20",
  "M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11",
]);
export const ReplaceAll = /* @__PURE__ */ leanIcon("replace-all", [
  "M14 14a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1",
  "M14 4a1 1 0 0 1 1-1",
  "M15 10a1 1 0 0 1-1-1",
  "M19 14a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1",
  "M21 4a1 1 0 0 0-1-1",
  "M21 9a1 1 0 0 1-1 1",
  "m3 7 3 3 3-3",
  "M6 10V5a2 2 0 0 1 2-2h2",
  ["rect", { x: "3", y: "14", width: "7", height: "7", rx: "1" }],
]);
export const RotateCw = /* @__PURE__ */ leanIcon("rotate-cw", [
  "M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8",
  "M21 3v5h-5",
]);
export const SquareArrowOutUpRight = /* @__PURE__ */ leanIcon(
  "square-arrow-out-up-right",
  [
    "M21 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h6",
    "m21 3-9 9",
    "M15 3h6v6",
  ],
);
export const SquareFunction = /* @__PURE__ */ leanIcon("square-function", [
  ["rect", { width: "18", height: "18", x: "3", y: "3", rx: "2", ry: "2" }],
  "M9 17c2 0 2.8-1 2.8-2.8V10c0-2 1-3.3 3.2-3",
  "M9 11.2h5.7",
]);
export const Target = /* @__PURE__ */ leanIcon("target", [
  ["circle", { cx: "12", cy: "12", r: "10" }],
  ["circle", { cx: "12", cy: "12", r: "6" }],
  ["circle", { cx: "12", cy: "12", r: "2" }],
]);
export const Unlink2 = /* @__PURE__ */ leanIcon("unlink2 lucide-unlink-2", [
  "M15 7h2a5 5 0 0 1 0 10h-2m-6 0H7A5 5 0 0 1 7 7h2",
]);
export const WholeWord = /* @__PURE__ */ leanIcon("whole-word", [
  ["circle", { cx: "7", cy: "12", r: "3" }],
  "M10 9v6",
  ["circle", { cx: "17", cy: "12", r: "3" }],
  "M14 7v8",
  "M22 17v1c0 .5-.5 1-1 1H3c-.5 0-1-.5-1-1v-1",
]);
export const Workflow = /* @__PURE__ */ leanIcon("workflow", [
  ["rect", { width: "8", height: "8", x: "3", y: "3", rx: "2" }],
  "M7 11v4a2 2 0 0 0 2 2h4",
  ["rect", { width: "8", height: "8", x: "13", y: "13", rx: "2" }],
]);
