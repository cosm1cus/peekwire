// What the window knows about rules, without any of its parts.

import type { BodyContent, ChangeKind, Edit, FlowDetail, Rule, RuleAction, RuleKind, Summary } from "./api";
import { size } from "./format";

/** In the order in which they work. */
export const KINDS: [RuleKind, name: string, explanation: string][] = [
  ["allow", "Allow", "Let only matching requests through. Everything else is blocked."],
  ["block", "Block", "Refuse matching requests with status 403."],
  ["mapRemote", "Map Remote", "Send requests to another server or path."],
  ["mapLocal", "Map Local", "Answer with your own text or files. The server is not asked."],
  ["noCache", "No Caching", "Always get a fresh copy from the server."],
  ["rewrite", "Rewrite", "Change headers, bodies, addresses or the status."],
  ["script", "Script", "Change messages with JavaScript."],
  ["breakpoint", "Breakpoint", "Stop messages so that you can look at them and change them."],
  ["dns", "DNS", "Reach a host at another IP address."],
  ["throttle", "Throttle", "Slow the network down."],
];

export const kindName = (kind: RuleKind) => KINDS.find(([key]) => key === kind)![1];

export const CHANGES: [Edit["on"], [ChangeKind, string][]][] = [
  [
    "request",
    [
      ["setHeader", "Set header"],
      ["addHeader", "Add header"],
      ["removeHeader", "Remove header"],
      ["setQuery", "Set query parameter"],
      ["removeQuery", "Remove query parameter"],
      ["replaceInUrl", "Replace in URL"],
      ["replaceInBody", "Replace in body"],
      ["setBody", "Set body"],
      ["setMethod", "Set method"],
    ],
  ],
  [
    "response",
    [
      ["setStatus", "Set status"],
      ["setHeader", "Set header"],
      ["addHeader", "Add header"],
      ["removeHeader", "Remove header"],
      ["replaceInBody", "Replace in body"],
      ["setBody", "Set body"],
    ],
  ],
];

/** The fields that belong to a kind of change. */
export const FIELDS: Record<ChangeKind, ("name" | "value" | "find" | "status")[]> = {
  setHeader: ["name", "value"],
  addHeader: ["name", "value"],
  removeHeader: ["name"],
  setMethod: ["value"],
  setQuery: ["name", "value"],
  removeQuery: ["name"],
  replaceInUrl: ["find", "value"],
  setStatus: ["status"],
  setBody: ["value"],
  replaceInBody: ["find", "value"],
};

/** Another kind of change that keeps what was entered. */
export function changeTo(edit: Edit, on: Edit["on"], change: ChangeKind): Edit {
  const next: Edit = { on, change };
  const fields = FIELDS[change];
  if (fields.includes("name")) next.name = edit.name ?? "";
  if (fields.includes("value")) next.value = edit.value ?? "";
  if (fields.includes("status")) next.status = edit.status ?? 200;
  if (fields.includes("find")) {
    next.find = edit.find ?? "";
    next.regex = edit.regex ?? false;
  }
  return next;
}

/** Download, upload in kilobits per second, delay in milliseconds. */
export const SPEEDS: [string, number, number, number][] = [
  ["GPRS", 50, 20, 500],
  ["Slow 3G", 400, 400, 2000],
  ["Fast 3G", 1600, 750, 560],
  ["4G", 9000, 9000, 170],
  ["DSL", 8000, 1000, 20],
];

const SCRIPT = `// Both functions are optional. Change what you get, or return
// { status, headers, body } from onRequest to answer yourself.

function onRequest(request) {
  request.headers.set("X-Debug", "1");
}

function onResponse(response, request) {
  // const data = JSON.parse(response.body);
  // response.body = JSON.stringify(data);
}
`;

export function newAction(kind: RuleKind): RuleAction {
  switch (kind) {
    case "mapRemote":
      return { kind, to: "" };
    case "mapLocal":
      return {
        kind,
        status: 200,
        headers: [["Content-Type", "application/json"]],
        body: { text: "" },
      };
    case "rewrite":
      return { kind, edits: [{ on: "request", change: "setHeader", name: "", value: "" }] };
    case "script":
      return { kind, source: SCRIPT };
    case "breakpoint":
      return { kind, request: true, response: true };
    case "dns":
      return { kind, address: "127.0.0.1" };
    case "throttle": {
      const [, downloadKbps, uploadKbps, delayMs] = SPEEDS[2]!;
      return { kind, delayMs, downloadKbps, uploadKbps };
    }
    default:
      return { kind };
  }
}

export const newRule = (action: RuleAction, url = ""): Rule => ({
  ...action,
  id: 0,
  name: "",
  enabled: true,
  match: { url, regex: false, methods: [] },
  byAi: false,
});

/** The address of a request, as a rule names it: without its query. */
export function addressOf(flow: Summary | FlowDetail): string {
  const url = "asked" in flow && flow.asked ? flow.asked[1] : flow.url;
  return url.replace(/[?#].*$/, "");
}

/** Whether a rule is about a host as a whole, and never about a path. */
export const isForHost = (kind: RuleKind) => kind === "dns";

/** Describe the body itself, which will be another one. */
const FRAMING = /^(content-length|content-encoding|transfer-encoding|connection|date)$/i;

const CHARSET = /(;\s*charset\s*=\s*)("[^"]*"|[^;\s]*)/i;
const isType = (name: string) => name.toLowerCase() === "content-type";

/** The text of an answer for a rule, and what the user has to know about it. */
export function answerText(
  detail: FlowDetail,
  { data, note }: BodyContent,
): { text: string | null; note: string | null } {
  const type = detail.responseHeaders.find(([name]) => isType(name))?.[1] ?? "";
  const charset = CHARSET.exec(type)?.[2]?.replaceAll('"', "") || "utf-8";
  const isPart = note === "cut" || note === "damaged" || detail.responseBody.partial;
  let text: string | null = null;
  try {
    // The end of a part may split a character.
    text = new TextDecoder(charset, { fatal: true }).decode(data, { stream: isPart });
  } catch {
    // Not text, or an encoding that nobody knows.
  }
  // Only UTF-16 has zero bytes in ordinary text.
  if (text === null || text.includes("\0")) {
    return { text: null, note: "This answer could not be read as text. Choose a file to answer with it." };
  }
  return {
    text,
    note: isPart
      ? `Only the first ${size(data.length)} of the answer are here. Choose a file to answer with all of it.`
      : null,
  };
}

/** Answer the way the server just did. The text of a rule is sent as UTF-8. */
export const likeResponse = (detail: FlowDetail, body: string | null): RuleAction => ({
  kind: "mapLocal",
  status: detail.status ?? 200,
  headers: detail.responseHeaders
    .filter(([name]) => !FRAMING.test(name))
    .map(([name, value]) => [
      name,
      body !== null && isType(name) ? value.replace(CHARSET, "$1utf-8") : value,
    ]),
  body: { text: body ?? "" },
});

/** What a rule does, in a few words. */
export function describe(rule: Rule): string {
  switch (rule.kind) {
    case "mapRemote":
      return `→ ${rule.to}`;
    case "mapLocal":
      return "file" in rule.body ? `${rule.status} from ${rule.body.file}` : `${rule.status} from text`;
    case "rewrite":
      return rule.edits.length === 1 ? "1 change" : `${rule.edits.length} changes`;
    case "breakpoint":
      return [rule.request && "request", rule.response && "response"].filter(Boolean).join(" and ");
    case "dns":
      return `→ ${rule.address}`;
    case "throttle":
      return [
        rule.delayMs > 0 && `${rule.delayMs} ms`,
        rule.downloadKbps > 0 && `↓ ${rule.downloadKbps} kbit/s`,
        rule.uploadKbps > 0 && `↑ ${rule.uploadKbps} kbit/s`,
      ]
        .filter(Boolean)
        .join("  ");
    default:
      return "";
  }
}

/** The place in the whole list to move a rule to, so that it trades places
 *  with the next one of its kind. `null` at the end. */
export function placeFor(rules: Rule[], rule: Rule, step: 1 | -1): number | null {
  const same = rules.filter((other) => other.kind === rule.kind);
  const other = same[same.indexOf(rule) + step];
  return other ? rules.indexOf(other) : null;
}
