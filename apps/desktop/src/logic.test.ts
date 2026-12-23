import { expect, test } from "vitest";
import type { BodyNote, Changes, FlowDetail, Summary } from "./api";
import { differs, previousLike, requestPairs, sideBySide } from "./compare";
import { asTable, COLUMNS, EMPTY_LAYOUT, isShown, template } from "./columns";
import { said } from "./copying";
import { fromPaste, parseCurl, words } from "./curl";
import { compile, describe as describeQuery, EMPTY_QUERY, pathOf, type Query } from "./filter";
import {
  duration,
  formatHeaders,
  hexLine,
  isText,
  keepBreaks,
  parseHeaders,
  prettyJson,
  size,
} from "./format";
import { byApp, covers } from "./hosts";
import { letterOf } from "./keys";
import { sameProgram, toProgram } from "./programs";
import { addressOf, answerText, changeTo, describe, likeResponse, newAction, newRule, placeFor } from "./rules";
import { all, extend, NOTHING_SELECTED, one, toggle } from "./selection";
import { Traffic } from "./traffic";
import { placeAt } from "./useRows";

const flow = (id: number, change: Partial<Summary> = {}): Summary => ({
  id,
  kind: "http",
  method: "GET",
  url: `https://api.example.com/items/${id}`,
  host: "api.example.com",
  app: "chrome",
  status: 200,
  mime: "application/json",
  requestSize: 0,
  responseSize: id,
  messages: 0,
  started: 0,
  duration: 1,
  error: null,
  source: null,
  byRules: false,
  paused: false,
  operation: null,
  problem: null,
  ...change,
});

const changes = (flows: Summary[], change: Partial<Changes> = {}): Changes => ({
  revision: 1,
  generation: 0,
  oldest: 1,
  flows,
  more: false,
  ...change,
});

const passes = (query: Partial<Query>, change: Partial<Summary> = {}) =>
  compile({ ...EMPTY_QUERY, ...query })(flow(1, change));

test.each<[string, Partial<Summary>, boolean]>([
  ["", {}, true],
  ["items", {}, true],
  ["ITEMS chrome", {}, true],
  ["items firefox", {}, false],
  ["-items", {}, false],
  ["-firefox", {}, true],
  ["-", {}, true],
  ["status:200", {}, true],
  ["op:cart", { operation: "query Cart" }, true],
  ["op:cart", {}, false],
  ["cart", { operation: "query Cart" }, true],
  ["not_found", { problem: "gRPC 5 NOT_FOUND" }, true],
  ["status:2xx", {}, true],
  ["status:4xx", { status: 404 }, true],
  ["status:4xx", { status: null }, false],
  ["-status:2xx", {}, false],
  ["status:", {}, true],
  ["method:get", {}, true],
  ["method:ge", {}, false],
  ["host:items", {}, false],
  ["host:example", {}, true],
  ["host:=API.example.com", {}, true],
  ["host:=example.com", {}, false],
  ["-host:=example.com", {}, true],
  ["host:=", {}, true],
  ["path:items", {}, true],
  ["path:example", {}, false],
  ["app:unknown", { app: null }, true],
  ["type:json", {}, true],
  ["https://api.example.com/items", {}, true],
])("filter %j", (text, change, expected) => {
  expect(passes({ text }, change)).toBe(expected);
});

test("categories", () => {
  expect(passes({ category: "api" })).toBe(true);
  expect(passes({ category: "api" }, { mime: "image/svg+xml" })).toBe(false);
  expect(passes({ category: "media" }, { mime: "image/svg+xml" })).toBe(true);
  expect(passes({ category: "failed" })).toBe(false);
  expect(passes({ category: "failed" }, { status: 500 })).toBe(true);
  expect(passes({ category: "failed" }, { error: "refused" })).toBe(true);
});

test("paths", () => {
  const path = (url: string) => pathOf(flow(1, { url }));
  expect(path("https://a.b/c?d=e://f")).toBe("/c?d=e://f");
  expect(path("https://a.b")).toBe("/");
  expect(path("a.b:443")).toBe("");
});

test("traffic follows additions, updates, removals and clearing", () => {
  const traffic = new Traffic();
  const ids = () => {
    traffic.setQuery(traffic.getView().query);
    return traffic.getView().rows.map((row) => row.id);
  };
  // 1 changed after 3 arrived.
  traffic.apply(changes([flow(2), flow(3), flow(1)]));
  expect(ids()).toEqual([1, 2, 3]);
  traffic.apply(changes([flow(2, { status: 500 })]));
  expect(ids()).toEqual([1, 2, 3]);
  expect(traffic.get(2)?.status).toBe(500);
  traffic.apply(changes([flow(4)], { oldest: 3 }));
  expect(ids()).toEqual([3, 4]);
  expect(traffic.get(4)?.id).toBe(4);
  expect(traffic.get(1)).toBeUndefined();
  traffic.apply(changes([flow(5)], { generation: 1, oldest: 5 }));
  expect(ids()).toEqual([5]);
  traffic.apply(changes([], { generation: 2, oldest: 6 }));
  expect(ids()).toEqual([]);
});

test("sorting and groups", () => {
  const traffic = new Traffic();
  traffic.apply(changes([flow(1, { responseSize: 5 }), flow(2, { app: null }), flow(3)]));
  traffic.setSort({ key: "size", descending: true });
  expect(traffic.getView().rows.map((row) => row.id)).toEqual([1, 3, 2]);
  expect(traffic.getView().apps).toEqual([
    { name: "Unknown app", count: 1 },
    { name: "chrome", count: 2 },
  ]);
});

test("a hundred thousand rows are filtered fast", () => {
  const traffic = new Traffic();
  traffic.apply(changes(Array.from({ length: 100_000 }, (_, i) => flow(i + 1))));
  traffic.setQuery({ ...EMPTY_QUERY, text: "warm-up" });
  const start = performance.now();
  traffic.setQuery({ ...EMPTY_QUERY, text: "items/99 status:2xx" });
  const took = performance.now() - start;
  expect(traffic.getView().rows.length).toBe(1111);
  // Generous for slow CI machines. Usually it takes about a tenth.
  expect(took).toBeLessThan(400);
});

test("JSON is indented without changing its content", () => {
  expect(prettyJson('{"a":[1,{"b":"x, {y}: \\" z"}],"c":{},"d":[]}')).toBe(
    '{\n  "a": [\n    1,\n    {\n      "b": "x, {y}: \\" z"\n    }\n  ],\n  "c": {},\n  "d": []\n}',
  );
  const exact = '{"id":12345678901234567890,"id":1.10}';
  expect(prettyJson(exact)?.replace(/\s/g, "")).toBe(exact);
  expect(prettyJson(" 1 ")).toBe("1");
  const nested = JSON.stringify({ a: [[1, 2], [{}, null, true]], "": "\n\\" });
  expect(prettyJson(nested)).toBe(JSON.stringify(JSON.parse(nested), null, 2));
});

test("very long or deep JSON does no harm", () => {
  for (const part of ["a", "\\n"]) {
    const long = JSON.stringify(part.repeat(10_000_000));
    // The comparison of Vitest would print it.
    expect(prettyJson(`[${long}]`) === `[\n  ${long}\n]`).toBe(true);
  }
  expect(prettyJson("[".repeat(100_000) + "]".repeat(100_000))).toBeNull();
});

test.each(["", "{", '{"a"}x', "[1 2]", "{]", "hello", '{"a":}', "[1,]", "[,1]", '"open', "a:1", "1,2"])(
  "%j is not JSON",
  (text) => expect(prettyJson(text)).toBeNull(),
);

test("numbers for people", () => {
  expect([0, 999, 1000, 9_960, 999_499, 999_500, 5e9].map(size)).toEqual([
    "0 B", "999 B", "1.0 kB", "10 kB", "999 kB", "1.0 MB", "5.0 GB",
  ]);
  expect([0.2, 12.4, 999.6, 61_000].map(duration)).toEqual(["<1 ms", "12 ms", "1.0 s", "1 min 1 s"]);
});

test("lists higher than an element can be are seen to their end", () => {
  const start = { scrollTop: 0, shift: 0 };
  expect(placeAt(9000, 300, 90_000, start)).toEqual({ scrollTop: 9000, shift: 0 });
  // 64 MB in lines of 16 bytes.
  const full = 4 * 1024 * 1024 * 18;
  const max = 10_000_000;
  const place = (scrollTop: number, last = start) => placeAt(scrollTop, 300, full, last);
  // The wheel leaves nothing out.
  expect(place(100)).toEqual({ scrollTop: 100, shift: 0 });
  // The scroll bar goes to the same part, and the wheel goes on from there.
  const middle = place((max - 300) / 2);
  expect(middle.scrollTop + middle.shift).toBe((full - 300) / 2);
  expect(place(middle.scrollTop - 100, middle).shift).toBe(middle.shift);
  // The last row ends where the element does, and the first begins there.
  for (const last of [start, middle, { scrollTop: max - 400, shift: 5 }]) {
    expect(place(max - 300, last).shift).toBe(full - max);
    expect(place(0, last).shift).toBe(0);
  }
});

test("text and binary content", () => {
  const encode = (text: string) => new TextEncoder().encode(text);
  expect(isText(encode("привіт\n"))).toBe(true);
  // A character lies across the end of the sample.
  expect(isText(encode(`x${"і".repeat(5000)}`))).toBe(true);
  expect(isText(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 1]))).toBe(false);
  expect(hexLine(encode("Hello, World! 123"), 1)).toEqual({
    offset: "00000010",
    hex: `33${" ".repeat(46)}`,
    text: "3",
  });
});

test("headers are edited as text", () => {
  const text = "Accept: */*\n\nX-Time: 10:30 \nx-empty:";
  expect(parseHeaders(text)).toEqual({
    headers: [
      ["Accept", "*/*"],
      ["X-Time", "10:30"],
      ["x-empty", ""],
    ],
    wrong: null,
  });
  expect(parseHeaders("a: b\nno colon\n: c").wrong).toBe(2);
  expect(formatHeaders([["A", "b"]])).toBe("A: b");
});

test("an edited body keeps its line breaks", () => {
  // Each edit begins with what the one before it left.
  const edit = (before: string, change: (shown: string) => string, original = before) =>
    keepBreaks(change(before.replace(/\r\n?/g, "\n")), before, original);
  const form = "--x\r\nContent-Type: text/plain\r\n\r\none\ntwo\r\n--x--\r\n";
  expect(edit(form, (shown) => shown)).toBe(form);
  expect(edit(form, (shown) => shown.replace("two", "2"))).toBe(form.replace("two", "2"));
  expect(edit(form, (shown) => shown.replace("text/plain", "a\nb: c"))).toBe(form.replace("text/plain", "a\r\nb: c"));
  expect(edit(form, (shown) => shown.slice(0, -1))).toBe(form.slice(0, -2));
  expect(edit(form, (shown) => `\n${shown}`)).toBe(`\r\n${form}`);
  expect(edit("a\r\n\r\nb", () => "a\nb")).toBe("a\r\nb");
  expect(edit("a\rb", (shown) => `${shown}c`)).toBe("a\rbc");
  expect(edit("", () => "a\nb", form)).toBe("a\r\nb");
  expect(edit("a\nb", (shown) => `${shown}\nc`)).toBe("a\nb\nc");
});

test("opened files are listed and can be chosen", () => {
  const traffic = new Traffic();
  traffic.apply(changes([flow(1), flow(2, { source: "a.har" }), flow(3, { source: "a.har" })]));
  traffic.setQuery({ ...EMPTY_QUERY, source: "a.har" });
  expect(traffic.getView().sources).toEqual([{ name: "a.har", count: 2 }]);
  expect(traffic.getView().rows.map((row) => row.id)).toEqual([2, 3]);
});

test("a new request is shown even if the filter hides it", () => {
  const traffic = new Traffic();
  traffic.apply(changes([flow(1), flow(2)]));
  const query = { ...EMPTY_QUERY, text: "path:1" };
  traffic.setQuery(query);
  traffic.reveal(3);
  expect(traffic.getView().query).toEqual(query);
  traffic.apply(changes([flow(3)]));
  traffic.setSort({ key: "id", descending: false });
  expect(traffic.getView().rows).toHaveLength(3);
});

test("a rule moves past the next one of its kind", () => {
  const rule = (id: number, kind: "block" | "noCache") => ({ ...newRule({ kind }), id });
  const rules = [rule(1, "block"), rule(2, "noCache"), rule(3, "block")];
  expect(placeFor(rules, rules[0]!, 1)).toBe(2);
  expect(placeFor(rules, rules[2]!, -1)).toBe(0);
  expect(placeFor(rules, rules[0]!, -1)).toBeNull();
  expect(placeFor(rules, rules[1]!, 1)).toBeNull();
});

test("another kind of change keeps what fits", () => {
  const edit = changeTo(
    { on: "request", change: "replaceInUrl", find: "a", value: "b", regex: true },
    "response",
    "setHeader",
  );
  expect(edit).toEqual({ on: "response", change: "setHeader", name: "", value: "b" });
});

test("a rule about a request leaves out its query", () => {
  expect(addressOf(flow(1, { url: "https://a.example/b?c=d#e" }))).toBe("https://a.example/b");
  const detail = {
    ...flow(1),
    asked: ["GET", "https://old.example/x?y"],
    responseHeaders: [
      ["Content-Type", "text/html"],
      ["Content-Encoding", "gzip"],
      ["content-length", "5"],
    ],
  } as FlowDetail;
  // Rules look at what the application asked for.
  expect(addressOf(detail)).toBe("https://old.example/x");
  expect(likeResponse(detail, "hello")).toEqual({
    kind: "mapLocal",
    status: 200,
    headers: [["Content-Type", "text/html"]],
    body: { text: "hello" },
  });
});

test("an answer becomes the text of a rule", () => {
  const read = (type: string, bytes: number[], note: BodyNote = "whole") => {
    const detail = {
      ...flow(1), responseHeaders: [["Content-Type", type]], responseBody: { partial: false },
    } as unknown as FlowDetail;
    const answer = answerText(detail, { note, data: Uint8Array.from(bytes) });
    const rule = likeResponse(detail, answer.text);
    return { ...answer, type: rule.kind === "mapLocal" && rule.headers[0]![1] };
  };
  expect(read('text/html; Charset="windows-1251"; a=b', [0xef, 0xf0, 0xe8])).toEqual({
    text: "при", note: null, type: "text/html; Charset=utf-8; a=b",
  });
  expect(read("text/plain;charset=utf-16le", [0x3f, 4])).toMatchObject({ text: "п", type: "text/plain;charset=utf-8" });
  expect(read("text/html", [0xd0, 0xbf])).toEqual({ text: "п", note: null, type: "text/html" });
  for (const [type, bytes] of [
    ["text/html", [0xef, 0xf0]], ["image/png", [0x50, 0]], ["text/html; charset=unheard-of", [0x50]],
  ] as const) {
    const { text, note, type: kept } = read(type, [...bytes]);
    expect([text, kept]).toEqual([null, type]);
    expect(note).toContain("could not be read");
  }
  const part = read("text/html", [0x50, 0xd0], "cut");
  expect(part.text).toBe("P");
  expect(part.note).toContain("Only the first 2 B");
});

test("rules are described in a few words", () => {
  expect(describe(newRule(newAction("throttle")))).toBe("560 ms  ↓ 1600 kbit/s  ↑ 750 kbit/s");
  expect(describe(newRule(newAction("breakpoint")))).toBe("request and response");
  expect(describe(newRule({ kind: "mapLocal", status: 404, headers: [], body: { file: "a" } }))).toBe(
    "404 from a",
  );
});

test("headers are compared without regard to order and case", () => {
  const pairs = sideBySide(
    [["Accept", "a"], ["Set-Cookie", "1"], ["set-cookie", "2"], ["Old", "x"]],
    [["set-cookie", "1"], ["accept", "a"], ["Set-Cookie", "3"], ["New", "y"]],
    true,
  );
  expect(pairs.filter(differs)).toEqual([
    { name: "set-cookie", first: "2", second: "3" },
    { name: "Old", first: "x", second: null },
    { name: "New", first: null, second: "y" },
  ]);
  const detail = (url: string) =>
    ({ ...flow(1, { url }), requestVersion: "", requestHeaders: [] }) as unknown as FlowDetail;
  const found = requestPairs(detail("https://a.b/c?x=1&y=2"), detail("https://a.b/c?y=2&x=3"));
  expect(found.filter(differs)).toEqual([{ name: "?x", first: "1", second: "3" }]);
});

test("the previous request like this one is found", () => {
  const at = (id: number, path: string, change = {}) => flow(id, { url: `https://a.b${path}`, ...change });
  const rows = [at(5, "/x?n=5"), at(3, "/x"), at(4, "/y"), at(2, "/x"), at(1, "/x"), at(6, "/x", { method: "POST" })];
  expect(previousLike(rows[0]!, rows)?.id).toBe(3);
  expect(previousLike(rows[4]!, rows)).toBeUndefined();
});

test("programs are found by a name or a path", () => {
  expect(toProgram(' "C:\\Games\\My Game.EXE" ')).toBe("My Game.EXE");
  expect(toProgram("curl")).toBe("curl.exe");
  expect(toProgram("curl.com.exe")).toBe("curl.com.exe");
  for (const text of ["", "  ", "C:\\Games\\", "a\tb", "*.exe"]) expect(toProgram(text)).toBeNull();
  expect(sameProgram("Discord.exe", "DISCORD.EXE")).toBe(true);
});

test("shortcuts work in every layout", () => {
  for (const [key, code, expected] of [
    ["c", "KeyC", "c"], ["C", "KeyC", "c"], ["с", "KeyC", "c"], ["С", "KeyC", "c"], ["ф", "KeyA", "a"],
    ["α", "KeyA", "a"], ["ื", "KeyN", "n"],
    // Dvorak, AZERTY and Polish name their letters themselves.
    ["j", "KeyC", "j"], ["c", "KeyI", "c"], ["a", "KeyQ", "a"], [",", "KeyM", null], ["ć", "KeyC", null],
    ["Enter", "Enter", null], ["5", "Digit5", null], ["ї", "BracketRight", null], ["©", "KeyC", null],
  ] as const) {
    expect(letterOf({ key, code })).toBe(expected);
  }
});

test("rows are chosen like files", () => {
  const rows = [1, 2, 3, 4, 5].map((id) => flow(id));
  const ids = (selection: { ids: ReadonlySet<number> }) => [...selection.ids].sort();
  const range = extend(one(2), rows, 4);
  expect(ids(range)).toEqual([2, 3, 4]);
  // The anchor stays, so the range can turn around.
  expect(ids(extend(range, rows, 1))).toEqual([1, 2]);
  expect(ids(toggle(range, 3))).toEqual([2, 4]);
  expect(toggle(one(3), 3)).toBe(NOTHING_SELECTED);
  expect(ids(all(NOTHING_SELECTED, rows))).toEqual([1, 2, 3, 4, 5]);
  expect(ids(extend(NOTHING_SELECTED, rows, 3))).toEqual([3]);
});

test("columns follow the room and the user", () => {
  const names = (width: number, shown = {}) =>
    COLUMNS.filter((column) => isShown(column, shown, width)).map(({ key }) => key);
  expect(names(1000)).toHaveLength(9);
  expect(names(800)).not.toContain("type");
  expect(names(800)).toContain("app");
  expect(names(700)).not.toContain("app");
  expect(names(700, { app: true, path: false })).toEqual(expect.arrayContaining(["app", "path"]));
  const two = COLUMNS.filter(({ key }) => key === "host" || key === "path");
  expect(template(two, EMPTY_LAYOUT, 1000)).toEqual({ columns: "minmax(120px, 260px) minmax(140px, 1fr)", least: 294 });
  expect(template(two, { widths: { host: 400, path: 300 }, shown: {} }, 0).columns).toBe("400px 300px");
});

test("rows are copied for a spreadsheet", () => {
  const [head, row] = asTable([flow(1, { method: "POST", duration: 20 })]).split("\n");
  expect(head!.split("\t")).toHaveLength(8);
  expect(row!.split("\t").slice(1)).toEqual([
    "200", "POST", "https://api.example.com/items/1", "chrome", "json", "1 B", "20 ms",
  ]);
});

test("a server cannot put a formula into a spreadsheet", () => {
  for (const mime of ['text/=hyperlink("http://a.b/"&d2)', 'text/"=1+1"', "text/+1", "application/@sum(a1)"]) {
    expect(asTable([flow(1, { mime })]).split("\t").at(-3)).toBe(`'${mime.replace(/^\w+\//, "")}`);
  }
});

test("copying is confirmed in words", () => {
  const copied = { copied: 1, skipped: 0, hasSecrets: false };
  expect(said("url", copied, false)).toBe("Copied the URL.");
  expect(said("curl", { copied: 10, skipped: 2, hasSecrets: true }, false)).toBe(
    "Copied 10 cURL commands. 2 had nothing to copy. They contain cookies or tokens.",
  );
  expect(said("har", { ...copied, hasSecrets: true }, true)).toContain("are hidden");
});

test("words of a shell", () => {
  expect(words(`a 'b c' "d \\"e\\"" f\\ g h'i'"j"`)).toEqual(["a", "b c", 'd "e"', "f g", "hij"]);
  expect(words("a \\\n b ^\r\n c `\n d")).toEqual(["a", "b", "c", "d"]);
  expect(words(`$'\\u0457 \\xd1\\x97 it\\'s\\n' ''`)).toEqual(["ї ї it's\n", ""]);
  expect(words("a 'b")).toBeNull();
});

test("cURL commands become requests", () => {
  const draft = (text: string) => parseCurl(text)!.draft;
  expect(draft(`curl 'https://a.b/c?d=1' -H 'accept: */*' -H 'x-empty;' --compressed`)).toEqual({
    method: "GET", url: "https://a.b/c?d=1", headers: [["accept", "*/*"], ["x-empty", ""]], body: "", http1Only: false,
  });
  const post = draft(`curl -sSL -XPUT https://a.b --http1.1 -u me:pass --json '{"a":1}'`);
  expect(post).toMatchObject({ method: "PUT", body: '{"a":1}', http1Only: true });
  expect(post.headers).toContainEqual(["Authorization", "Basic bWU6cGFzcw=="]);
  expect(post.headers).toContainEqual(["Content-Type", "application/json"]);
  expect(draft("curl a.b -d x=1 --data-urlencode 'y=a b'")).toMatchObject({
    method: "POST", url: "http://a.b", body: "x=1&y=a%20b",
    headers: [["Content-Type", "application/x-www-form-urlencoded"]],
  });
  expect(draft("curl -G https://a.b/?c=1 -d d=2")).toMatchObject({ method: "GET", url: "https://a.b/?c=1&d=2", body: "" });
  expect(draft("curl -I https://a.b").method).toBe("HEAD");
  const odd = parseCurl("curl https://a.b -x proxy:1 --cert me.pem -d @body.json")!;
  expect(odd).toMatchObject({ left: ["-x", "--cert"], file: true, draft: { url: "https://a.b", method: "POST" } });
  for (const text of ["curly https://a.b", "curl", "curl 'https://a.b", "wget https://a.b"]) {
    expect(parseCurl(text)).toBeNull();
  }
});

test("commands for cmd are read", () => {
  // As Chrome writes them, and with the line breaks of the clipboard of Windows.
  const text = [
    'curl ^"https://a.b/x?a=1^&b=^%^20^" ^',
    '  -H ^"accept: */*^" ^',
    '  -H ^"content-type: application/json^" ^',
    '  --data-raw ^"^{^\\^"a^\\^":^\\^"1^^2 ^\\^\\n^\\^"^}^',
    "",
    'end^"',
  ];
  for (const lineEnd of ["\n", "\r\n"]) {
    expect(parseCurl(text.join(lineEnd))).toEqual({
      draft: {
        method: "POST", url: "https://a.b/x?a=1&b=%20", http1Only: false,
        headers: [["accept", "*/*"], ["content-type", "application/json"]], body: '{"a":"1^2 \\n"}\nend',
      },
      left: [], file: false,
    });
  }
  expect(parseCurl("curl https://a.b/?a=1^&b=2 -d x")!.draft.url).toBe("https://a.b/?a=1&b=2");
  expect(parseCurl('curl ^"https://a.b')).toBeNull();
  // In other shells, ^ is an ordinary character.
  expect(parseCurl(`curl 'https://a.b' -d '^"a^"'`)!.draft.body).toBe('^"a^"');
});

test("of several cURL commands, only the first is taken", () => {
  const first = "curl 'https://a.example/one' -H 'X-One: 1'";
  const second = "curl 'https://b.example/two' -X 'DELETE' -H 'Authorization: Bearer s'";
  const cmd = 'curl ^"https://a.example/one^" ^\r\n  -H ^"X-One: 1^"';
  for (const text of [
    `${first}\n\n${second}`, `${first}\r\n${second}`, `${first}; ${second}`, `${first};${second}`, `${first} && ${second}`,
    `${first} & ${second}`, `${first}|${second}`, `${first} > one.json\n${second}`, `${first}\n- ${second}`,
    `$ ${first}\nIt's "fine\n$ ${second}`, `${first} --next 'https://b.example' -H 'Authorization: Bearer s'`,
    `${cmd} &\r\n\r\n${second}`,
  ]) {
    expect(parseCurl(text)).toEqual({
      draft: { method: "GET", url: "https://a.example/one", headers: [["X-One", "1"]], body: "", http1Only: false },
      left: ["the other commands"], file: false,
    });
  }
  // One command, although nothing says that its lines go on.
  expect(parseCurl("curl https://a.b/?c=1&d=2;e\n  -H 'x: y'\n--data-raw 'a\n\ncurl b'\n")).toMatchObject({
    draft: { url: "https://a.b/?c=1&d=2;e", headers: [["x", "y"], expect.anything()], body: "a\n\ncurl b" }, left: [],
  });
  expect(parseCurl("curl https://a.b | jq .")!.left).toEqual([]);
});

test("long cURL commands are read fast", () => {
  const start = performance.now();
  for (const part of ["\n", ";", "x;", "^", " -H a:b", " --json x", "\\\n", "'a'"]) {
    parseCurl(`curl https://a.b ${part.repeat(100_000)}`);
    parseCurl(`curl https://a.b\nx ${part.repeat(100_000)}`);
  }
  expect(performance.now() - start).toBeLessThan(4000);
});

test("options and data are read like curl does", () => {
  const draft = (text: string) => parseCurl(text)!.draft;
  for (const option of ["--max-redirs 5", "-D -", "-r 0-9", "-sSK f", "--noproxy '*'", "--not-yet-known 5"]) {
    expect(draft(`curl ${option} https://a.b/x`).url).toBe("https://a.b/x");
  }
  const lines = '{"index":{}}\n{"a":1}\n';
  expect(draft(`curl https://a.b -d '${lines}'`).body).toBe(lines);
  expect(draft("curl -d '' https://a.b")).toMatchObject({ method: "POST", body: "" });
  expect(draft("curl -G -d '' https://a.b")).toMatchObject({ method: "GET", url: "https://a.b", headers: [] });
  expect(draft("curl 'https://a.b' -X 'POST' -H 'Content-Type:' --data-raw 'x'").headers).toEqual([]);
});

test("addresses are pasted, too", () => {
  expect(fromPaste(" https://a.b/c \n")!.draft).toMatchObject({ method: "GET", url: "https://a.b/c" });
  expect(fromPaste("hello https://a.b")).toBeNull();
});

test("hosts belong to apps", () => {
  const apps = byApp([flow(1), flow(2, { host: "b.c" }), flow(3), flow(4, { app: null })]);
  expect(apps).toEqual([
    { app: "chrome", count: 3, hosts: [{ name: "api.example.com", count: 2 }, { name: "b.c", count: 1 }] },
    { app: "Unknown app", count: 1, hosts: [{ name: "api.example.com", count: 1 }] },
  ]);
  for (const [pattern, host, expected] of [
    ["*.example.com", "a.b.example.com", true], ["*.example.com", "example.com", false],
    ["Example.com", "example.COM", true], ["a.b", "axb", false], ["*", "x", true], ["", "x", false],
  ] as const) {
    expect(covers(pattern, host)).toBe(expected);
  }
});

test("one app shows only its hosts, even before its first request", () => {
  const traffic = new Traffic();
  traffic.apply(changes([flow(1), flow(2, { app: "Mail", host: "mail.example" })]));
  traffic.setQuery({ ...EMPTY_QUERY, host: "api.example.com" });
  traffic.setQuery({ ...EMPTY_QUERY, host: "api.example.com", app: "Mail" });
  let view = traffic.getView();
  expect(view.query.host).toBeNull();
  expect(view.hosts).toEqual([{ name: "mail.example", count: 1 }]);
  expect(view.apps).toHaveLength(2);
  traffic.setQuery({ ...EMPTY_QUERY, app: "Spotify" });
  view = traffic.getView();
  expect(view.rows).toEqual([]);
  expect(view.apps).toContainEqual({ name: "Spotify", count: 0 });
  expect(describeQuery({ ...view.query, category: "failed" })).toBe("No failed requests from Spotify.");
});
