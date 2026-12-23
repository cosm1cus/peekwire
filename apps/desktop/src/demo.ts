// Invented traffic for working on the window without the Rust side.
// `?rows=100000` fills the list, `?rate=50` sets the new requests per second,
// `?empty` starts as on the first day, `?mac` leaves out what only Windows can do.

import type {
  Android, Approval, Backend, BodyInfo, Capture, Connections, Device, FlowDetail, Message, Paused, Rules, Special, Status, Summary, Trust,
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
    operation: null, problem: null,
    responseSize: (id * 7919) % 180_000, duration: 8 + ((id * 37) % 900),
  };
  if (id % 41 === 0) {
    return {
      ...base, kind: "clientTlsFailed", method: "CONNECT", url: `${host}:443`, status: null,
      mime: null, responseSize: 0, duration: 3, error: "received fatal alert: UnknownCA",
    };
  }
  if (id % 19 === 0) {
    const failed = id % 38 === 0;
    return {
      ...base, method: "POST", url: "https://api.shop.example/graphql", host: "api.shop.example", mime: "application/json",
      operation: failed ? "mutation AddToCart" : "query Cart", requestSize: 420, problem: failed ? "The item is sold out" : null,
    };
  }
  if (id % 43 === 0) {
    return {
      ...base, method: "POST", url: "https://grpc.shop.example/shop.v1.Orders/List", host: "grpc.shop.example", mime: "application/grpc",
      requestSize: 24, problem: id % 86 === 0 ? "gRPC 5 NOT_FOUND: no such order" : null,
    };
  }
  if (id % 47 === 0) {
    return { ...base, url: "https://api.shop.example/v2/prices", host: "api.shop.example", mime: "text/event-stream" };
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

const SPECIAL: Record<Special["kind"], Special> = {
  graphQl: {
    kind: "graphQl",
    operations: [{
      kind: "query", name: "Cart", query: "query Cart($id: ID!) {\n  cart(id: $id) {\n    total\n    items { sku quantity }\n  }\n}",
      variables: { id: "c_81723" },
    }],
  },
  events: {
    kind: "events", more: false,
    events: Array.from({ length: 40 }, (_, i) => ({
      event: i % 5 ? "price" : "ping", id: String(i), data: JSON.stringify({ sku: "A-1", price: 100 + i }), unfinished: false,
    })),
  },
  messages: {
    kind: "messages", trailers: [], cut: false, choose: true,
    messages: [
      { size: 24, typeName: null, text: '1: "ord_81723"\n2: 14990', isJson: false, note: null },
      { size: 31, typeName: "shop.v1.Order", text: '{\n  "id": "ord_81724",\n  "total": 990\n}', isJson: true, note: null },
    ],
  },
};

/** Not a real code, only something that looks like one. */
const QR = {
  size: 29,
  path: Array.from({ length: 29 * 29 }, (_, i) => [i % 29, Math.floor(i / 29)] as const)
    .filter(([x, y]) => {
      const corner = (a: number, b: number) => {
        const d = Math.max(Math.abs(x - a), Math.abs(y - b));
        return d > 4 ? null : d !== 2 && d !== 4;
      };
      return corner(3, 3) ?? corner(25, 3) ?? corner(3, 25) ?? (x * 7 + y * 13 + x * y) % 3 === 0;
    })
    .map(([x, y]) => `M${x} ${y}h1v1h-1z`).join(""),
};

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
    onlyApp: null, bypass: [], rejected: empty ? [] : [{ host: "claude.example", app: "Claude.exe" }],
    ai: { enabled: false, port: 9091, hosts: [], url: null, token: null, error: null },
    network: false, upstream: null, systemProxy: !empty, systemProxySupported: true, restoreAtLogin: false, captureSupported: !params.has("mac"),
    certificatePath: "C:\\Users\\you\\AppData\\Roaming\\PeekWire\\ca.pem",
    browsers: [{ id: "chrome", name: "Chrome" }, { id: "firefox", name: "Firefox" }],
    shells: params.has("mac") ? ["posix"] : ["powerShell", "posix"],
  };
  const connections: Connections = {
    upstream: { enabled: false, kind: "http", host: "", port: 0, user: "", direct: [] }, hasPassword: false,
    reverse: empty ? [] : [{ port: 8000, target: "https://api.shop.example", error: null }],
    certificates: empty ? [] : [{ id: 1, name: "partner.p12", hosts: "*.partner.example", error: null }],
    schemas: empty ? [] : [{ path: "C:\\shop\\protos", messages: 12, errors: ["old/cart.proto: import 'money.proto' not found"] }],
  };
  let devices: Device[] = empty ? [] : [
    { address: "192.168.1.23", name: "iPhone", allowed: true, connected: true, trusts: true },
    { address: "192.168.1.31", name: "Android", allowed: true, connected: true, trusts: false },
  ];
  if (params.has("stranger")) devices.push({ address: "192.168.1.40", name: null, allowed: false, connected: false, trusts: false });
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
  const capture: Capture = {
    on: false, problem: null, chosen: empty ? [] : ["Game.exe", "Launcher.exe"],
    running: ["Launcher", "chrome", "Chat", "Music", "Code", "explorer++", "Updater"].map((name, i) => ({
      name: `${name}.exe`, online: i < 4,
    })),
  };
  const android: Android = {
    sdk: params.has("no-sdk") ? null : "C:\\Android\\Sdk",
    devices: empty ? [] : [
      { name: "Pixel_9", running: true, connected: false },
      { name: "Tablet", running: false, connected: false },
    ],
  };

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
          ["host", flow.host], ["accept", "application/json"], ["content-type", flow.mime === "application/grpc" ? flow.mime : "application/json"], ["user-agent", "Demo/1.0 (made up)"],
          ["cookie", `session=${"0123456789abcdef".repeat(8)}`],
        ],
        responseHeaders: flow.status
          ? [
              ["content-type", `${flow.mime ?? "text/plain"}; charset=utf-8`],
              ["cache-control", "max-age=0, must-revalidate"],
              ["set-cookie", "a=1; Path=/; HttpOnly"], ["set-cookie", "b=2; Path=/"],
            ]
          : [],
        requestTrailers: [],
        responseTrailers: flow.mime === "application/grpc" ? [["grpc-status", flow.problem ? "5" : "0"]] : [],
        requestBody: info(flow.requestSize), responseBody: info(flow.responseSize),
        server: { address: "203.0.113.7:443", tlsVersion: "TLSv1.3", cipher: "TLS13_AES_256_GCM_SHA384", reused, proxy: null, clientCertificate: null },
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
      const text = mime.includes("json") ? JSON_BODY.replace(/\d(?=[,}\]\s])/, String(id % 10))
        : mime.includes("svg") ? SVG
        : mime.includes("css") ? ":root {\n  --brand: #0b6e4f;\n}\n/* made up */\n"
        : 'export const answer = 42;\nconsole.log("made up", answer);\n';
      return { note: "whole", data: new TextEncoder().encode(text) };
    },
    async view(id, request) {
      const flow = find(id);
      if (request && flow?.operation) return SPECIAL.graphQl;
      if (flow?.mime === "application/grpc") return SPECIAL.messages;
      return flow?.mime === "text/event-stream" && !request ? SPECIAL.events : null;
    },
    messageTypes: async () => ["shop.v1.Cart", "shop.v1.Order"],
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
    setRestoreAtLogin: (on) => after(() => { status.restoreAtLogin = on; }),
    openBrowser: () => after(() => {}, 300),
    openTerminal: () => after(() => {}, 300),
    copyTerminalLine: () => navigator.clipboard.writeText(". '/peekwire.sh'"),
    capture: async () => structuredClone(capture),
    setCapture: (on) => after(() => {
      if (on && params.has("refuse")) throw "Windows did not get your permission";
      capture.on = on;
    }, 800),
    setCaptured: (programs) => after(() => { capture.chosen = programs; }),
    runningApps: async () => ["chrome", "Code", "Mail", "Music", "Notes", "Slack", "Spotify", "Telegram"],
    setOnlyApp: (name) => after(() => { status.onlyApp = name; }),
    android: async () => structuredClone(android),
    chooseAndroidSdk: () => after(() => { android.sdk = "D:\\Android\\Sdk"; }),
    openAndroid: (name) => after(() => {
      const device = android.devices.find((one) => one.name === name)!;
      device.running = device.connected = true;
    }, 2500),
    installOnAndroid: () => after(() => {}, 1000).then(() => true),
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
    connections: async () => structuredClone(connections),
    setUpstream: (upstream, password) => after(() => {
      connections.upstream = upstream;
      if (password !== null) connections.hasPassword = password !== "";
      status.upstream = upstream.enabled ? `${upstream.host}:${upstream.port}` : null;
    }),
    setReverse: (reverse) => after(() => {
      const wrong = reverse.find(({ target }) => !/^https?:\/\//.test(target));
      if (wrong) throw `${wrong.port}: the server must look like https://api.example.com`;
      connections.reverse = reverse.map((one) => ({ ...one, error: null }));
    }),
    addClientCertificate: (path, password, hosts) => after(() => {
      if (password === "") throw "the file has a password";
      connections.certificates.push({ id: Date.now(), name: path.split("\\").at(-1)!, hosts, error: null });
    }),
    removeClientCertificate: (id) => after(() => {
      connections.certificates = connections.certificates.filter((one) => one.id !== id);
    }),
    addSchemas: (folder) => after(() => {
      connections.schemas.push({ path: folder ? "C:\\more\\protos" : "C:\\more\\cart.proto", messages: 3, errors: [] });
    }),
    removeSchema: (path) => after(() => {
      connections.schemas = connections.schemas.filter((one) => one.path !== path);
    }),
    phones: async () => structuredClone({
      on: status.network, devices,
      addresses: status.network ? ["192.168.1.10 Wi-Fi", "172.20.0.1 vEthernet"].map((text) => {
        const [address, network] = text.split(" ") as [string, string];
        return { address, network, link: `http://${address}:9090/k7mq2wxhtb`, qr: QR };
      }) : [],
    }),
    setNetwork: (on) => after(() => { status.network = on; }, 200),
    allowDevice: (address) => after(() => {
      devices = devices.map((one) => (one.address === address ? { ...one, allowed: true } : one));
    }),
    forgetDevice: (address) => after(() => { devices = devices.filter((one) => one.address !== address); }),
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
    copyText: (text) => navigator.clipboard.writeText(text),
    async copyFlows(ids, format, hideSecrets) {
      const found = ids.map(find).filter((flow) => flow !== undefined);
      const fits = found.filter((flow) => format === "url" || flow.kind === "http" || (format !== "curl" && flow.kind === "webSocket"));
      if (fits.length === 0) throw "only HTTP requests can be copied as cURL commands";
      const cookie = hideSecrets ? "[hidden]" : "session=0123456789abcdef";
      await navigator.clipboard.writeText(fits.map(({ url }) => format === "url" ? url : `curl '${url}' \\\n  -H 'cookie: ${cookie}'`).join(format === "url" ? "\n" : "\n\n"));
      return { copied: fits.length, skipped: ids.length - fits.length, hasSecrets: !/^url$|Body/.test(format) };
    },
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
    waiting: async () => structuredClone({ capturing: capture.on,
      paused, approvals, rules: revision, strangers: devices.filter((one) => !one.allowed),
    }),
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
