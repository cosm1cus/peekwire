import type { Summary } from "./api";
import { appOf, pathOf } from "./filter";
import { duration, size, time } from "./format";
import type { SortKey } from "./traffic";

export type ColumnKey =
  | "time" | "status" | "method" | "host" | "path" | "app" | "type" | "size" | "duration";

export interface Column {
  key: ColumnKey;
  name: string;
  /** In pixels, until the user chooses another. */
  width: number;
  sort?: SortKey;
  end?: boolean;
  /** Left out if the list is narrower than this, unless the user wants it. */
  room?: number;
}

export const COLUMNS: Column[] = [
  { key: "time", name: "Time", width: 62, sort: "id" },
  { key: "status", name: "Status", width: 52, sort: "status" },
  { key: "method", name: "Method", width: 66 },
  { key: "host", name: "Host", width: 120 },
  { key: "path", name: "Path", width: 140 },
  { key: "app", name: "App", width: 92, room: 740 },
  { key: "type", name: "Type", width: 72, room: 900 },
  { key: "size", name: "Size", width: 58, sort: "size", end: true },
  { key: "duration", name: "Duration", width: 62, sort: "duration", end: true },
];

/** What the user changed. Everything else follows the content and the room. */
export interface Layout {
  widths: Partial<Record<ColumnKey, number>>;
  shown: Partial<Record<ColumnKey, boolean>>;
}

export const EMPTY_LAYOUT: Layout = { widths: {}, shown: {} };
export const MIN_WIDTH = 40;
const MAX_WIDTH = 2000;
const MAX_HOST = 260;
/** Between two columns, and at both ends of a row. */
export const GAP = 10;
export const EDGE = 12;

const STORED = "columns";

export function loadLayout(): Layout {
  try {
    const { widths, shown } = JSON.parse(localStorage.getItem(STORED) ?? "{}") as Partial<Layout>;
    return { widths: { ...widths }, shown: { ...shown } };
  } catch {
    return EMPTY_LAYOUT;
  }
}

export const saveLayout = (layout: Layout) =>
  localStorage.setItem(STORED, JSON.stringify(layout));

export const isShown = ({ key, room = 0 }: Column, shown: Layout["shown"], width: number) =>
  key === "path" || (shown[key] ?? width >= room);

export const clampWidth = (width: number) =>
  Math.round(Math.min(Math.max(width, MIN_WIDTH), MAX_WIDTH));

/**
 * The value for `grid-template-columns`, and the least room it takes. `host` is
 * the width of the longest one: it is shown whole if there is room.
 */
export function template(columns: Column[], layout: Layout, host: number) {
  const parts = columns.map(({ key, width }) => {
    const own = layout.widths[key];
    if (own !== undefined) return `${own}px`;
    if (key === "host") return `minmax(${width}px, ${Math.min(Math.max(host, width), MAX_HOST)}px)`;
    // Takes what the others leave.
    return key === "path" ? `minmax(${width}px, 1fr)` : `${width}px`;
  });
  const total = columns.reduce((sum, { key, width }) => sum + (layout.widths[key] ?? width), 0);
  return { columns: parts.join(" "), least: total + GAP * (columns.length - 1) + EDGE * 2 };
}

/** What a cell says, for measuring and for copying. */
export function cellText(flow: Summary, key: ColumnKey): string {
  switch (key) {
    case "time":
      return time(flow.started).slice(0, 8);
    case "status":
      return statusText(flow);
    case "method":
      return flow.method;
    case "host":
      return flow.host;
    case "path":
      return [flow.operation, pathOf(flow) || flow.error].filter(Boolean).join(" ");
    case "app":
      return appOf(flow);
    case "type":
      return typeOf(flow);
    case "size":
      return flow.responseSize > 0 ? size(flow.responseSize) : "";
    case "duration":
      return flow.duration === null ? "" : duration(flow.duration);
  }
}

export function statusText(flow: Summary): string {
  if (flow.paused) return "Paused";
  if (flow.status !== null) return flow.problem === null ? String(flow.status) : `${flow.status} !`;
  if (flow.error !== null) return "Error";
  if (flow.kind === "tunnel") return "Tunnel";
  return flow.kind === "unused" ? "Unused" : "…";
}

export const typeOf = (flow: Summary) =>
  flow.kind === "webSocket"
    ? "websocket"
    : (flow.mime?.replace(/^(application|text)\//, "").replace(/^(vnd\.|x-)/, "") ?? "");

const FONT = '13px system-ui, "Segoe UI", sans-serif';
const MONO = '12px ui-monospace, "Cascadia Mono", "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", monospace';
let canvas: CanvasRenderingContext2D | null = null;

/** The room that the longest of these texts needs. */
export function measure(texts: Iterable<string>, mono: boolean): number {
  // Only the longest few can be the widest.
  const longest: string[] = [];
  for (const text of texts) {
    if (longest.length < 12) longest.push(text);
    else {
      const least = longest.reduce((min, one, i) => (one.length < longest[min]!.length ? i : min), 0);
      if (text.length > longest[least]!.length) longest[least] = text;
    }
  }
  canvas ??= document.createElement("canvas").getContext("2d");
  if (!canvas) return 0;
  canvas.font = mono ? MONO : FONT;
  let widest = 0;
  for (const text of longest) widest = Math.max(widest, canvas.measureText(text).width);
  return Math.ceil(widest) + 2;
}

export function fit(column: Column, rows: Summary[]): number {
  const mono = column.key === "host" || column.key === "path";
  function* texts() {
    for (const row of rows) yield cellText(row, column.key);
  }
  // The arrow of a sorted column needs some room, too.
  return clampWidth(Math.max(measure(texts(), mono), measure([`${column.name} ↓`], false)));
}

/** Rows that can be pasted into a spreadsheet. */
export function asTable(flows: Summary[]): string {
  // A server must not be able to put a formula there, also not in quotes.
  const clean = (text: string) => text.replace(/[\t\r\n]+/g, " ").replace(/^(?=\s*["=+@-])/, "'");
  const lines = flows.map((flow) =>
    [
      time(flow.started), statusText(flow), flow.method, flow.url, appOf(flow), typeOf(flow),
      cellText(flow, "size"), cellText(flow, "duration"),
    ].map(clean).join("\t"),
  );
  return ["Time\tStatus\tMethod\tURL\tApp\tType\tSize\tDuration", ...lines].join("\n");
}
