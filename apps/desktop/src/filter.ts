import type { Summary } from "./api";

export type Category = "all" | "api" | "page" | "media" | "socket" | "failed";

export interface Query {
  text: string;
  category: Category;
  /** Exact, chosen in the sidebar. */
  app: string | null;
  host: string | null;
  source: string | null;
}

export const EMPTY_QUERY: Query = {
  text: "",
  category: "all",
  app: null,
  host: null,
  source: null,
};

/** Rows without a known application are grouped under this name. */
export const UNKNOWN_APP = "Unknown app";

export const appOf = (flow: Summary) => flow.app ?? UNKNOWN_APP;

export const isFailed = (flow: Summary) =>
  flow.error !== null || flow.problem !== null || (flow.status !== null && flow.status >= 400);

type Test = (flow: Summary) => boolean;

const CATEGORIES: Record<Category, Test> = {
  all: () => true,
  api: (f) =>
    /json|xml|grpc|protobuf|event-stream|form-urlencoded/.test(f.mime ?? "") &&
    !/svg|xhtml/.test(f.mime ?? ""),
  page: (f) => /html|css|javascript|ecmascript|font|wasm/.test(f.mime ?? ""),
  media: (f) => /^(image|audio|video)\//.test(f.mime ?? ""),
  socket: (f) => f.kind === "webSocket",
  failed: isFailed,
};

/**
 * Terms are separated by spaces and must all apply. `-` in front excludes.
 * `status:4xx`, `method:post`, `host:`, `path:`, `app:`, `type:` and `op:` (the
 * GraphQL operation) look at one column, anything else at the whole row.
 * `host:=` names the whole host.
 */
export function compile(query: Query): Test {
  const tests: Test[] = [];
  const category = CATEGORIES[query.category];
  if (query.category !== "all") tests.push(category);
  if (query.app !== null) tests.push((f) => appOf(f) === query.app);
  if (query.host !== null) tests.push((f) => f.host === query.host);
  if (query.source !== null) tests.push((f) => f.source === query.source);
  for (const term of query.text.toLowerCase().split(/\s+/)) {
    const negative = term.startsWith("-");
    const test = compileTerm(negative ? term.slice(1) : term);
    if (test) tests.push(negative ? (f) => !test(f) : test);
  }
  return (flow) => tests.every((test) => test(flow));
}

function compileTerm(term: string): Test | null {
  const [, field, value] = /^(status|method|host|path|app|type|op):(.*)$/.exec(term) ?? [];
  if (field === undefined || value === undefined) {
    return term === "" ? null : (f) => rowIncludes(f, term);
  }
  // Still being typed.
  if (value === "" || (field === "host" && value === "=")) return null;
  switch (field) {
    case "status":
      return (f) => statusMatches(f.status, value);
    case "method":
      return (f) => f.method.toLowerCase() === value;
    case "host":
      if (value.startsWith("=")) return (f) => f.host.toLowerCase() === value.slice(1);
      return (f) => f.host.toLowerCase().includes(value);
    case "path":
      return (f) => pathOf(f).toLowerCase().includes(value);
    case "app":
      return (f) => appOf(f).toLowerCase().includes(value);
    case "op":
      return (f) => (f.operation ?? "").toLowerCase().includes(value);
    default:
      return (f) => (f.mime ?? "").includes(value);
  }
}

const KIND_NAMES: Record<Category, string> = {
  all: "requests",
  api: "API requests",
  page: "requests for parts of pages",
  media: "images, sounds or videos",
  socket: "WebSocket connections",
  failed: "failed requests",
};

/** Says why nothing is shown. */
export function describe({ text, category, app, host, source }: Query): string {
  const parts = [
    `No ${KIND_NAMES[category]}`,
    app !== null && `from ${app}`,
    host !== null && `to ${host}`,
    source !== null && `in ${source}`,
    text.trim() && `that match “${text.trim()}”`,
  ];
  return `${parts.filter(Boolean).join(" ")}.`;
}

/** `404`, `4xx` or just `4`. */
function statusMatches(status: number | null, value: string): boolean {
  return status !== null && String(status).startsWith(value.replace(/x+$/, ""));
}

/** Terms contain no spaces, so a match never spans two columns. */
function rowIncludes(flow: Summary, term: string): boolean {
  const has = (text: string | null) => text !== null && text.toLowerCase().includes(term);
  return (
    has(flow.url) ||
    has(flow.method) ||
    has(flow.app) ||
    has(flow.mime) ||
    has(flow.error) ||
    has(flow.operation) ||
    has(flow.problem) ||
    (flow.status !== null && String(flow.status).includes(term))
  );
}

/** Everything after the host. Tunnels have only an address. */
export function pathOf(flow: Summary): string {
  const scheme = flow.url.indexOf("://");
  if (scheme < 0) return "";
  const slash = flow.url.indexOf("/", scheme + 3);
  return slash < 0 ? "/" : flow.url.slice(slash);
}
