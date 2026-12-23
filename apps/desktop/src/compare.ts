import type { FlowDetail, Summary } from "./api";
import { pathOf } from "./filter";

/** One line of the comparison. `null` where there is nothing. */
export interface Pair {
  name: string;
  first: string | null;
  second: string | null;
}

export const differs = (pair: Pair) => pair.first !== pair.second;

/**
 * Put headers or parameters side by side. Their order means nothing, except
 * among those with the same name.
 */
export function sideBySide(
  first: [string, string][],
  second: [string, string][],
  ignoreCase: boolean,
): Pair[] {
  const pairs: Pair[] = [];
  const keyOf = (name: string) => (ignoreCase ? name.toLowerCase() : name);
  const open = new Map<string, Pair[]>();
  for (const [name, value] of first) {
    const pair: Pair = { name, first: value, second: null };
    pairs.push(pair);
    const key = keyOf(name);
    open.set(key, [...(open.get(key) ?? []), pair]);
  }
  for (const [name, value] of second) {
    const pair = open.get(keyOf(name))?.shift();
    if (pair) pair.second = value;
    else pairs.push({ name, first: null, second: value });
  }
  return pairs;
}

const pathOnly = (flow: Summary) => pathOf(flow).split("?")[0]!;

function queryOf(url: string): [string, string][] {
  const start = url.indexOf("?");
  return start < 0 ? [] : [...new URLSearchParams(url.slice(start).split("#")[0])];
}

export function requestPairs(a: FlowDetail, b: FlowDetail): Pair[] {
  const line = (name: string, of: (flow: FlowDetail) => string): Pair => ({
    name,
    first: of(a),
    second: of(b),
  });
  return [
    line("Method", (flow) => flow.method),
    line("Host", (flow) => flow.host),
    line("Path", pathOnly),
    ...sideBySide(queryOf(a.url), queryOf(b.url), false).map((p) => ({ ...p, name: `?${p.name}` })),
    line("Version", (flow) => flow.requestVersion),
    ...sideBySide(a.requestHeaders, b.requestHeaders, true),
  ];
}

export function responsePairs(a: FlowDetail, b: FlowDetail): Pair[] {
  const status = (flow: FlowDetail) => flow.status?.toString() ?? flow.error;
  return [
    { name: "Status", first: status(a), second: status(b) },
    { name: "Version", first: a.responseVersion, second: b.responseVersion },
    ...sideBySide(a.responseHeaders, b.responseHeaders, true),
    ...sideBySide(a.responseTrailers, b.responseTrailers, true),
  ];
}

/** The last request before `flow` that went to the same place. */
export function previousLike(flow: Summary, all: Summary[]): Summary | undefined {
  const path = pathOnly(flow);
  let best: Summary | undefined;
  for (const other of all) {
    if (
      other.id < flow.id && other.id > (best?.id ?? 0) && other.kind === flow.kind &&
      other.method === flow.method && other.host === flow.host &&
      other.operation === flow.operation && pathOnly(other) === path
    ) {
      best = other;
    }
  }
  return best;
}
