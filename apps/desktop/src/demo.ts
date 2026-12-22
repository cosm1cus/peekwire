// Invented traffic for working on the window without the Rust side.
// `?rows=100000` fills the list, `?rate=50` sets the new requests per second,
// `?empty` starts as on the first day.

import type {
  Approval, Backend, BodyInfo, FlowDetail, Message, Paused, Rules, Status, Summary, Trust,
} from "./api";
import { newAction, newRule } from "./rules";

const HOSTS: [string, string, string[]][] = [
  ["api.shop.example", "chrome", ["/v2/cart", "/v2/products?page=2&sort=price", "/v2/session"]],
  ["cdn.shop.example", "chrome", ["/app.3f9a.js", "/theme.css", "/img/hero.webp"]],
  ["telemetry.vendor.example", "Code", ["/collect", "/v1/events"]],
  ["registry.npmjs.org", "node", ["/react", "/vite", "/typescript"]],
  ["updates.example.org", "updater", ["/manifest.json"]],
];

const pick = <T>(list: T[], n: number): T => list[n % list.length]!;

function invent(id: number, started: number): Summary {
  const [host, app, paths] = pick(HOSTS, (id * 7) >> 2);
  const path = pick(paths, id);
  const base = {
    id, host, app, started,
    kind: "http" as const, method: "GET", url: `https://${host}${path}`,
    status: 200, requestSize: 0, messages: 0, error: null, source: null, byRules: id % 17 === 0, paused: false,
    responseSize: (id * 7919) % 180_000, duration: 8 + ((id * 37) % 900),
  };
  if (id % 41 === 0) {
    return {
      ...base, kind: "clientTlsFailed", method: "CONNECT", url: `${host}:443`, status: null,
      mime: null, responseSize: 0, duration: 3, error: "received fatal alert: UnknownCA",
    };
  }
  if (id % 37 === 0) {
    return {
      ...base, kind: "webSocket", url: "https://live.shop.example/socket", host: "live.shop.example",
      status: 101, mime: null, messages: 2500, requestSize: 40_000, responseSize: 160_000,
    };
  }
  if (id % 31 === 0) {
    return {
      ...base, kind: "unused", method: "CONNECT", url: `${host}:443`, status: null, mime: null,
      responseSize: 0,
    };
  }
  if (id % 29 === 0) {
    return {
      ...base, kind: "tunnel", method: "CONNECT", url: `${host}:443`, status: null, mime: null,
      duration: null,
    };
  }
  const mime = path.endsWith(".js") ? "text/javascript"
    : path.endsWith(".css") ? "text/css"
    : path.endsWith(".webp") ? "image/svg+xml"
    : "application/json";
  if (id % 11 === 0) return { ...base, method: "POST", mime, status: 422, requestSize: 128 };
  if (id % 23 === 0) return { ...base, mime, status: 503 };
  if (id % 13 === 0) return { ...base, mime, status: 304, responseSize: 0 };
  return { ...base, mime };
}

const JSON_BODY = JSON.stringify({
  id: "ord_81723", total: 149.9, currency: "EUR", paid: false, note: "Залиште біля дверей",
  items: [{ sku: "A-1", quantity: 2, tags: ["new", "sale"] }, { sku: "B-7", quantity: 1, tags: [] }],
  customer: { name: "Test Person", address: null },
}).replace("149.9", "12345678901234567890");

const SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 200"><rect width="320" height="200" fill="#0b6e4f"/><circle cx="160" cy="100" r="60" fill="#f2b33d"/></svg>';

export function demo(params: URLSearchParams): Backend {
  const empty = params.has("empty");
  const rows = empty ? 0 : Number(params.get("rows") ?? 400);
  const rate = empty ? 0 : Number(params.get("rate") ?? 2);
  const now = Date.now();
  let flows = Array.from({ length: rows }, (_, i) => invent(i + 1, now - (rows - i) * 180));
  let next = rows + 1;
  let generation = 0;
  let trust: Trust = empty ? "untrusted" : "trusted";
  const status: Status = {
    version: "0.0.0-demo", address: "127.0.0.1:9090", error: null, port: 9090, paused: false,
    bypass: [], rejected: empty ? [] : [{ host: "claude.example", app: "Claude.exe" }],
    ai: { enabled: false, port: 9091, hosts: [], url: null, token: null, error: null },
    systemProxy: !empty, systemProxySupported: true,
    certificatePath: "C:\\Users\\you\\AppData\\Roaming\\PeekWire\\ca.pem",
  };
  const rules: Rules = {
    enabled: true, wrong: [], problem: null,
    rules: empty ? [] : [
      { ...newRule({ kind: "mapRemote", to: "http://localhost:3000" }, "api.shop.example/v2/*"), id: 1, name: "Local API" },
      { ...newRule(newAction("rewrite"), "*.shop.example"), id: 2, byAi: true },
      { ...newRule(newAction("rewrite"), "cdn.shop.example"), id: 3, enabled: false },
      { ...newRule(newAction("breakpoint"), "api.shop.example/v2/cart"), id: 4 },
    ],
  };
  let revision = 0;
  let paused: Paused[] = params.has("paused")
    ? [1, 2, 3].map((id) => ({
        id, flow: id, rule: "Breakpoint", response: id === 2, method: "POST", url: `https://api.shop.example/v2/cart?n=${id}`,
      }))
    : [];
  let approvals: Approval[] = params.has("approve")
    ? [{
        id: 1, client: "claude-code/2.1", title: "Add the rule Script \u201cFix the price\u201d",
        details: "For: api.shop.example/v2/cart\nScript:\nfunction onResponse(response) {\n  response.body = response.body.replace('12', '13');\n}",
        warning: "A script sees everything in the requests it is about, including passwords and tokens that are otherwise hidden from AI. Read it before you allow it.",
      }]
    : [];
  const rule = (id: number) => rules.rules.find((rule) => rule.id === id)!;
  if (rate > 0) {
    setInterval(() => {
      const count = Math.max(1, Math.round(rate / 10));
      for (let i = 0; i < count && !status.paused; i++) flows.push(invent(next++, Date.now()));
    }, Math.max(100, 1000 / rate));
  }
  const find = (id: number) => flows.find((flow) => flow.id === id);
  const info = (bytes: number): BodyInfo =>
    ({ size: bytes, kept: bytes, partial: false, state: "complete", evicted: false });
  const after = async (change: () => void, ms = 0) => {
    await new Promise((resolve) => setTimeout(resolve, ms));
    change();
  };
  return {
    async changes(revision) {
      const from = revision - (flows[0]?.id ?? 1) + 1;
      const batch = flows.slice(Math.max(0, from), Math.max(0, from) + 5000);
      const last = batch.at(-1)?.id ?? revision;
      return {
        revision: last, generation, oldest: flows[0]?.id ?? next, flows: batch,
        more: last < next - 1 && batch.length > 0,
      };
    },
    async flow(id): Promise<FlowDetail | null> {
      const flow = find(id);
      if (!flow) return null;
      const total = flow.duration ?? 0;
      const reused = id % 3 !== 0;
      return {
        ...flow, pid: 4242, appPath: `C:\\Program Files\\${flow.app}.exe`,
        requestVersion: "HTTP/2.0", responseVersion: flow.status ? "HTTP/2.0" : "",
        requestHeaders: [
          ["host", flow.host], ["accept", "application/json"], ["user-agent", "Demo/1.0 (made up)"],
          ["cookie", `session=${"0123456789abcdef".repeat(8)}`],
        ],
        responseHeaders: flow.status
          ? [
              ["content-type", `${flow.mime ?? "text/plain"}; charset=utf-8`],
              ["cache-control", "max-age=0, must-revalidate"],
              ["set-cookie", "a=1; Path=/; HttpOnly"], ["set-cookie", "b=2; Path=/"],
            ]
          : [],
        requestBody: info(flow.requestSize), responseBody: info(flow.responseSize),
        server: { address: "203.0.113.7:443", tlsVersion: "TLSv1.3", cipher: "TLS13_AES_256_GCM_SHA384", reused },
        phases: {
          dns: reused ? null : 9, connect: reused ? null : 21, tls: reused ? null : 34,
          send: flow.status ? 0.3 : null, wait: flow.status ? total * 0.7 : null,
          receive: flow.status ? total * 0.3 : null,
        },
        messagesEvicted: 0, tunnel: flow.kind === "tunnel" ? pick(["rejected", "bypassed", "notHttp"] as const, id) : null,
        asked: flow.byRules ? ["GET", "https://api.shop.example/v1/old"] : null,
        rules: flow.byRules ? ["Map Remote \u201cLocal API\u201d", "Script"] : [],
        notes: flow.byRules ? ["Script: price was 12"] : [],
      };
    },
    async body(id, request) {
      if (request) return { note: "whole", data: new TextEncoder().encode('{"made": "up"}') };
      const mime = find(id)?.mime ?? "";
      const text = mime.includes("json") ? JSON_BODY
        : mime.includes("svg") ? SVG
        : mime.includes("css") ? ":root {\n  --brand: #0b6e4f;\n}\n/* made up */\n"
        : 'export const answer = 42;\nconsole.log("made up", answer);\n';
      return { note: "whole", data: new TextEncoder().encode(text) };
    },
    async messages(_, skip): Promise<Message[]> {
      return Array.from({ length: Math.min(1000, 2500 - skip) }, (_, i) => {
        const n = skip + i;
        const text = JSON.stringify({ type: n % 2 ? "price" : "ping", sequence: n });
        const binary = n % 9 === 8;
        return {
          toServer: n % 2 === 0, text: binary ? null : text,
          bytes: binary ? [0, 1, 2, 250, n % 256] : null, size: binary ? 5 : text.length, at: n * 40,
        };
      });
    },
    clear: () => after(() => { flows = []; generation++; }),
    setPaused: (paused) => after(() => { status.paused = paused; }),
    status: async () => ({ ...status }),
    certificateTrust: async () => trust,
    setSystemProxy: (on) => after(() => { status.systemProxy = on; }, 300),
    installCertificate: () => after(() => { trust = "trusted"; }, 600),
    removeCertificate: () => after(() => { trust = "untrusted"; }, 300),
    setBypass: (hosts) => after(() => { status.bypass = hosts; }),
    setPort: (port) => after(() => {
      if (port < 1024) throw `cannot listen on 127.0.0.1:${port}: permission denied`;
      status.port = port;
      status.address = `127.0.0.1:${port}`;
    }),
    decryptAgain: ({ host, app }) => after(() => {
      status.rejected = status.rejected.filter((r) => r.host !== host || r.app !== app);
    }),
    setAi: ({ enabled, port, hosts }) => after(() => {
      status.ai = {
        enabled, port, hosts, error: null, url: enabled ? `http://127.0.0.1:${port}/mcp` : null,
        token: enabled ? "0123456789abcdef".repeat(4) : null,
      };
    }, 200),
    replaceAiToken: () => after(() => { status.ai.token = "fedcba9876543210".repeat(4); }),
    aiLog: async () => status.ai.enabled ? [
      { time: Date.now() - 4000, client: "claude-code/2.1", tool: "explain_failure", arguments: '{"id":396}', ok: true, size: 1630 },
      { time: Date.now() - 9000, client: "claude-code/2.1", tool: "find_requests", arguments: '{"status":"failed"}', ok: true, size: 2210 },
    ] : [],
    async repeat(id) {
      const flow = find(id);
      if (!flow) throw "this request is no longer kept";
      flows.push({ ...flow, id: next, started: Date.now(), app: "PeekWire" });
      return next++;
    },
    async send({ method, url }) {
      if (!/^https?:\/\/[^/\s]+/.test(url)) throw "the address must look like https://example.com/path";
      flows.push({ ...invent(1, Date.now()), id: next, method, url, host: new URL(url).hostname, app: "PeekWire" });
      return next++;
    },
    async draft(id) {
      const flow = find(id)!;
      return {
        method: flow.method, url: flow.url, http1Only: false, body: flow.requestSize > 0 ? '{"made": "up"}' : "",
        headers: [["accept", "application/json"], ["user-agent", "Demo/1.0 (made up)"]],
      };
    },
    copyCurl: (id) => navigator.clipboard.writeText(`curl '${find(id)?.url}'`),
    saveTraffic: async ({ ids }) => ids?.length ?? flows.length,
    async openTraffic() {
      const first = next;
      for (let i = 0; i < 20; i++) flows.push({ ...invent(next++, now - 86_400_000), source: "traffic.har" });
      return { count: 20, first, damaged: false };
    },
    rules: async () => structuredClone(rules),
    async saveRule(saved) {
      if (!saved.match.url) throw "enter an address, such as api.example.com/users/*";
      const known = rules.rules.findIndex((rule) => rule.id === saved.id);
      if (known >= 0) rules.rules[known] = { ...saved, byAi: false };
      else rules.rules.push({ ...saved, id: Math.max(0, ...rules.rules.map((r) => r.id)) + 1 });
      revision++;
      return saved.id;
    },
    deleteRule: (id) => after(() => { rules.rules = rules.rules.filter((rule) => rule.id !== id); revision++; }),
    enableRules: (on) => after(() => { rules.enabled = on; revision++; }),
    enableRule: (id, on) => after(() => { rule(id).enabled = on; revision++; }),
    moveRule: (id, to) => after(() => {
      const moved = rule(id);
      rules.rules = rules.rules.filter((rule) => rule !== moved);
      rules.rules.splice(to, 0, moved);
      revision++;
    }),
    choosePath: async (folder) => (folder ? "C:\\mocks" : "C:\\mocks\\cart.json"),
    waiting: async () => structuredClone({ paused, approvals, rules: revision }),
    pausedMessage: async (id) => ({
      status: id === 2 ? 200 : null, body: '{"made": "up"}',
      headers: [["content-type", "application/json"], ["x-made", "up"]],
    }),
    resume: (id) => after(() => { paused = paused.filter((p) => p.id !== id); }),
    resumeAll: () => after(() => { paused = []; }),
    decide: (id) => after(() => { approvals = approvals.filter((a) => a.id !== id); }),
    askAttention: async () => {},
  };
}
