// The commands of the Rust side. The types repeat `src-tauri/src/dto.rs`,
// `commands.rs` and the `Summary` of the store.

import { invoke, isTauri } from "@tauri-apps/api/core";

export type FlowKind =
  | "http"
  | "webSocket"
  | "tunnel"
  | "unused"
  | "connectFailed"
  | "clientTlsFailed"
  | "serverTlsFailed";

export interface Summary {
  id: number;
  kind: FlowKind;
  method: string;
  url: string;
  host: string;
  app: string | null;
  status: number | null;
  mime: string | null;
  requestSize: number;
  responseSize: number;
  messages: number;
  /** Milliseconds since 1970. */
  started: number;
  /** Milliseconds, once finished. */
  duration: number | null;
  error: string | null;
  /** The file it was opened from. */
  source: string | null;
  /** Rules did something here. */
  byRules: boolean;
  /** Waits at a breakpoint. */
  paused: boolean;
  /** What a GraphQL request asks for, such as `query Me`. */
  operation: string | null;
  /** The failure that GraphQL or gRPC reports in an answer with a good status. */
  problem: string | null;
}

export interface Changes {
  revision: number;
  generation: number;
  oldest: number;
  flows: Summary[];
  more: boolean;
}

export interface BodyInfo {
  size: number;
  kept: number;
  partial: boolean;
  state: "open" | "complete" | "broken";
  evicted: boolean;
}

export type PhaseName = "dns" | "connect" | "tls" | "send" | "wait" | "receive";

export interface FlowDetail extends Summary {
  pid: number | null;
  appPath: string | null;
  requestVersion: string;
  requestHeaders: [string, string][];
  requestBody: BodyInfo;
  requestTrailers: [string, string][];
  responseVersion: string;
  responseHeaders: [string, string][];
  responseBody: BodyInfo;
  responseTrailers: [string, string][];
  server: {
    address: string | null;
    tlsVersion: string | null;
    cipher: string | null;
    reused: boolean;
    /** The other proxy on the way to it. */
    proxy: string | null;
    /** Whether it got the client certificate it asked for. `null` if it did not ask. */
    clientCertificate: boolean | null;
  } | null;
  phases: Record<PhaseName, number | null>;
  messagesEvicted: number;
  tunnel: "bypassed" | "rejected" | "notHttp" | "networkCheck" | "otherApp" | null;
  /** The method and address before rules changed them. */
  asked: [string, string] | null;
  rules: string[];
  notes: string[];
}

export interface Message {
  toServer: boolean;
  text: string | null;
  bytes: number[] | null;
  size: number;
  at: number;
}

/** An app that did not accept the certificate for a host, so it is no longer decrypted. */
export interface RejectedHost {
  host: string;
  app: string | null;
}

/** The MCP server for AI clients. */
export interface AiSettings {
  enabled: boolean;
  port: number;
  hosts: string[];
}

/** One call of an AI client. */
export interface AiAction {
  time: number;
  client: string;
  tool: string;
  arguments: string;
  ok: boolean;
  size: number;
}

export interface Draft {
  method: string;
  url: string;
  headers: [string, string][];
  /** `null` if the body can only be sent as it is. */
  body: string | null;
  http1Only: boolean;
}

export interface Outgoing extends Draft {
  body: string;
  /** Send the body of this recorded request instead. */
  bodyOf: number | null;
}

export interface Saving {
  format: "session" | "har";
  /** Only these requests, or all. */
  ids: number[] | null;
  hideSecrets: boolean;
}

export type CopyFormat =
  | "url" | "curl" | "curlPowerShell" | "requestHeaders" | "responseHeaders" | "requestBody" | "responseBody" | "har";

export interface Copied {
  copied: number;
  /** They have no place in this format. */
  skipped: number;
  /** There are tokens, cookies or passwords in them, even if those were hidden. */
  hasSecrets: boolean;
}

export interface Opened {
  count: number;
  first: number | null;
  damaged: boolean;
}

/** One change of a rewrite rule. Only the fields that belong to `change` are set. */
export interface Edit {
  on: "request" | "response";
  change: ChangeKind;
  name?: string;
  value?: string;
  find?: string;
  regex?: boolean;
  status?: number;
}

export type ChangeKind =
  | "setHeader"
  | "addHeader"
  | "removeHeader"
  | "setMethod"
  | "setQuery"
  | "removeQuery"
  | "replaceInUrl"
  | "setStatus"
  | "setBody"
  | "replaceInBody";

export type RuleAction =
  | { kind: "allow" }
  | { kind: "block" }
  | { kind: "noCache" }
  | { kind: "mapRemote"; to: string }
  | {
      kind: "mapLocal";
      status: number;
      headers: [string, string][];
      body: { text: string } | { file: string };
    }
  | { kind: "rewrite"; edits: Edit[] }
  | { kind: "script"; source: string }
  | { kind: "breakpoint"; request: boolean; response: boolean }
  | { kind: "dns"; address: string }
  | { kind: "throttle"; delayMs: number; downloadKbps: number; uploadKbps: number };

export type RuleKind = RuleAction["kind"];

export type Rule = RuleAction & {
  /** 0 for a rule that was not saved yet. */
  id: number;
  name: string;
  enabled: boolean;
  match: { url: string; regex: boolean; methods: string[] };
  byAi: boolean;
};

export interface Rules {
  enabled: boolean;
  rules: Rule[];
  /** Rules that do nothing, with the reason. */
  wrong: [id: number, reason: string][];
  /** Why the file with the rules could not be read. */
  problem: string | null;
}

/** A message at a breakpoint. */
export interface Paused {
  id: number;
  flow: number;
  rule: string;
  /** The response waits, not the request. */
  response: boolean;
  method: string;
  url: string;
}

export interface PausedMessage {
  status: number | null;
  headers: [string, string][];
  /** `null` if it cannot be shown as text. */
  body: string | null;
}

/** What is left out stays as it is. */
export interface PausedEdits {
  method?: string;
  url?: string;
  status?: number;
  headers?: [string, string][];
  body?: string;
}

/** Something an AI client may only do if the user agrees. */
export interface Approval {
  id: number;
  client: string;
  title: string;
  details: string;
  warning: string | null;
}

/** What needs the user. */
export interface Waiting {
  paused: Paused[];
  approvals: Approval[];
  /** Devices that want to use the proxy but may not yet. */
  strangers: Device[];
  /** Another number means that the rules changed. */
  rules: number;
  /** The capture of programs is on. */
  capturing: boolean;
}

export interface ServerEvent {
  /** `null` for the usual kind, `message`. */
  event: string | null;
  id: string | null;
  data: string;
  unfinished: boolean;
}

export interface ProtoMessage {
  size: number;
  typeName: string | null;
  text: string;
  isJson: boolean;
  note: string | null;
}

/** A body of a known protocol, taken apart. */
export type Special =
  | {
      kind: "graphQl";
      operations: { kind: string | null; name: string | null; query: string | null; variables: unknown }[];
    }
  | { kind: "events"; events: ServerEvent[]; more: boolean }
  | {
      kind: "messages";
      messages: ProtoMessage[];
      trailers: [string, string][];
      /** The rest is missing. */
      cut: boolean;
      /** The type is unknown, so the user may choose it. */
      choose: boolean;
    };

/** Another proxy to go through. */
export interface Upstream {
  enabled: boolean;
  kind: "http" | "socks5";
  host: string;
  port: number;
  user: string;
  /** Hosts that are reached without it. */
  direct: string[];
}

/** A port that stands in for a server. */
export interface Reverse {
  port: number;
  target: string;
}

/** Everything between the proxy and other machines. */
export interface Connections {
  upstream: Upstream;
  hasPassword: boolean;
  reverse: (Reverse & { error: string | null })[];
  certificates: { id: number; name: string; hosts: string; error: string | null }[];
  schemas: { path: string; messages: number; errors: string[] }[];
}

/** Another device on the network. */
export interface Device {
  address: string;
  name: string | null;
  allowed: boolean;
  connected: boolean;
  trusts: boolean;
}

export interface Phones {
  on: boolean;
  addresses: {
    address: string;
    network: string;
    link: string;
    qr: { size: number; path: string } | null;
  }[];
  devices: Device[];
}

export interface Status {
  version: string;
  address: string | null;
  error: string | null;
  port: number;
  paused: boolean;
  bypass: string[];
  rejected: RejectedHost[];
  /** The only app that is decrypted, or `null` for all. */
  onlyApp: string | null;
  ai: AiSettings & { url: string | null; token: string | null; error: string | null };
  /** Other devices can reach the proxy. */
  network: boolean;
  /** The other proxy that everything goes through. */
  upstream: string | null;
  systemProxy: boolean;
  systemProxySupported: boolean;
  /** After a power cut, the system proxy is put back at the next sign-in. */
  restoreAtLogin: boolean;
  captureSupported: boolean;
  certificatePath: string;
  /** What can be started through the proxy. */
  browsers: Browser[];
  shells: Shell[];
}

export interface Browser {
  id: string;
  name: string;
}

export interface Program {
  /** Of its file, such as `Discord.exe`. */
  name: string;
  /** It is connected to other computers. */
  online: boolean;
}

/** Programs that go through PeekWire although they were not told to. */
export interface Capture {
  on: boolean;
  /** Why it ended by itself. */
  problem: string | null;
  chosen: string[];
  running: Program[];
}

export interface AndroidDevice {
  name: string;
  running: boolean;
  /** Its apps go through PeekWire. */
  connected: boolean;
}

export interface Android {
  /** `null` if there is no Android SDK. */
  sdk: string | null;
  devices: AndroidDevice[];
}

export type Shell = "powerShell" | "posix";

export type Trust = "trusted" | "notInBrowsers" | "untrusted";

export type BodyNote = "whole" | "cut" | "damaged" | "encoded";

export interface BodyContent {
  note: BodyNote;
  data: Uint8Array;
}

export interface Backend {
  changes(revision: number): Promise<Changes>;
  flow(id: number): Promise<FlowDetail | null>;
  body(id: number, request: boolean, limit: number): Promise<BodyContent>;
  /** `null` if the body is nothing special. `chosen` is the type of its messages. */
  view(id: number, request: boolean, chosen: string | null): Promise<Special | null>;
  /** All types in the `.proto` files. */
  messageTypes(): Promise<string[]>;
  messages(id: number, skip: number): Promise<Message[]>;
  clear(): Promise<void>;
  setPaused(paused: boolean): Promise<void>;
  status(): Promise<Status>;
  certificateTrust(): Promise<Trust>;
  setSystemProxy(on: boolean): Promise<void>;
  setRestoreAtLogin(on: boolean): Promise<void>;
  /** Start a program that goes through PeekWire. */
  openBrowser(id: string): Promise<void>;
  openTerminal(): Promise<void>;
  /** Copy a line that does the same for an open terminal. */
  copyTerminalLine(shell: Shell): Promise<void>;
  capture(): Promise<Capture>;
  /** Windows asks for permission, so this may take minutes. */
  setCapture(on: boolean): Promise<void>;
  setCaptured(programs: string[]): Promise<void>;
  /** Names as they are shown in the list. */
  runningApps(): Promise<string[]>;
  /** Pass on all other apps without decrypting them, until the window closes. */
  setOnlyApp(name: string | null): Promise<void>;
  android(): Promise<Android>;
  chooseAndroidSdk(): Promise<void>;
  /** Start and connect a device. May take minutes. */
  openAndroid(name: string): Promise<void>;
  /** `false` if the user chose no app. */
  installOnAndroid(name: string): Promise<boolean>;
  installCertificate(): Promise<void>;
  removeCertificate(): Promise<void>;
  setBypass(hosts: string[]): Promise<void>;
  setPort(port: number): Promise<void>;
  decryptAgain(rejected: RejectedHost): Promise<void>;
  connections(): Promise<Connections>;
  /** A `password` of `null` keeps the old one. */
  setUpstream(upstream: Upstream, password: string | null): Promise<void>;
  setReverse(reverse: Reverse[]): Promise<void>;
  addClientCertificate(path: string, password: string, hosts: string): Promise<void>;
  removeClientCertificate(id: number): Promise<void>;
  addSchemas(folder: boolean): Promise<void>;
  removeSchema(path: string): Promise<void>;
  phones(): Promise<Phones>;
  setNetwork(on: boolean): Promise<void>;
  allowDevice(address: string): Promise<void>;
  forgetDevice(address: string): Promise<void>;
  setAi(settings: AiSettings): Promise<void>;
  replaceAiToken(): Promise<void>;
  aiLog(): Promise<AiAction[]>;
  /** These two return the id of the new request. */
  repeat(id: number): Promise<number>;
  send(request: Outgoing): Promise<number>;
  draft(id: number): Promise<Draft>;
  copyText(text: string): Promise<void>;
  /** In the order of `ids`. */
  copyFlows(ids: number[], format: CopyFormat, hideSecrets: boolean): Promise<Copied>;
  /** `null` if the user chose no file. */
  saveTraffic(saving: Saving): Promise<number | null>;
  openTraffic(): Promise<Opened | null>;
  rules(): Promise<Rules>;
  /** Returns the id. */
  saveRule(rule: Rule): Promise<number>;
  deleteRule(id: number): Promise<void>;
  enableRules(on: boolean): Promise<void>;
  enableRule(id: number, on: boolean): Promise<void>;
  /** Put a rule at this place in the list. */
  moveRule(id: number, to: number): Promise<void>;
  /** `null` if the user chose nothing. */
  choosePath(folder: boolean): Promise<string | null>;
  waiting(): Promise<Waiting>;
  pausedMessage(id: number): Promise<PausedMessage>;
  /** `null` stops the message, and the application gets an error. */
  resume(id: number, edits: PausedEdits | null): Promise<void>;
  resumeAll(): Promise<void>;
  decide(id: number, allow: boolean): Promise<void>;
  /** Make the window stand out until the user looks at it. */
  askAttention(): Promise<void>;
}

const NOTES: BodyNote[] = ["whole", "cut", "damaged", "encoded"];

const tauri: Backend = {
  changes: (revision) => invoke("changes", { revision }),
  flow: (id) => invoke("flow", { id }),
  async body(id, request, limit) {
    const reply = new Uint8Array(await invoke<ArrayBuffer>("body", { id, request, limit }));
    return { note: NOTES[reply[0] ?? 0] ?? "whole", data: reply.subarray(1) };
  },
  view: (id, request, chosen) => invoke("view", { id, request, chosen }),
  messageTypes: () => invoke("message_types"),
  messages: (id, skip) => invoke("messages", { id, skip }),
  clear: () => invoke("clear"),
  setPaused: (paused) => invoke("set_paused", { paused }),
  status: () => invoke("status"),
  certificateTrust: () => invoke("certificate_trust"),
  setSystemProxy: (on) => invoke("set_system_proxy", { on }),
  setRestoreAtLogin: (on) => invoke("set_restore_at_login", { on }),
  openBrowser: (id) => invoke("open_browser", { id }),
  openTerminal: () => invoke("open_terminal"),
  copyTerminalLine: (shell) => invoke("copy_terminal_line", { shell }),
  capture: () => invoke("capture"),
  setCapture: (on) => invoke("set_capture", { on }),
  setCaptured: (programs) => invoke("set_captured", { programs }),
  runningApps: () => invoke("running_apps"),
  setOnlyApp: (name) => invoke("set_only_app", { name }),
  android: () => invoke("android"),
  chooseAndroidSdk: () => invoke("choose_android_sdk"),
  openAndroid: (name) => invoke("open_android", { name }),
  installOnAndroid: (name) => invoke("install_on_android", { name }),
  installCertificate: () => invoke("install_certificate"),
  removeCertificate: () => invoke("remove_certificate"),
  setBypass: (hosts) => invoke("set_bypass", { hosts }),
  setPort: (port) => invoke("set_port", { port }),
  decryptAgain: ({ host, app }) => invoke("decrypt_again", { host, appName: app }),
  connections: () => invoke("connections"),
  setUpstream: (settings, password) => invoke("set_upstream", { settings, password }),
  setReverse: (reverse) => invoke("set_reverse", { reverse }),
  addClientCertificate: (path, password, hosts) =>
    invoke("add_client_certificate", { path, password, hosts }),
  removeClientCertificate: (id) => invoke("remove_client_certificate", { id }),
  addSchemas: (folder) => invoke("add_schemas", { folder }),
  removeSchema: (path) => invoke("remove_schema", { path }),
  phones: () => invoke("phones"),
  setNetwork: (on) => invoke("set_network", { on }),
  allowDevice: (address) => invoke("allow_device", { address }),
  forgetDevice: (address) => invoke("forget_device", { address }),
  setAi: ({ enabled, port, hosts }) => invoke("set_ai", { settings: { enabled, port, hosts } }),
  replaceAiToken: () => invoke("replace_ai_token"),
  aiLog: () => invoke("ai_log"),
  repeat: (id) => invoke("repeat", { id }),
  send: (request) => invoke("send", { request }),
  draft: (id) => invoke("draft", { id }),
  copyText: (text) => invoke("copy_text", { text }),
  copyFlows: (ids, format, hideSecrets) => invoke("copy_flows", { ids, format, hideSecrets }),
  saveTraffic: (saving) => invoke("save_traffic", { saving }),
  openTraffic: () => invoke("open_traffic"),
  rules: () => invoke("rules"),
  saveRule: (rule) => invoke("save_rule", { rule }),
  deleteRule: (id) => invoke("delete_rule", { id }),
  enableRules: (on) => invoke("enable_rules", { on }),
  enableRule: (id, on) => invoke("enable_rule", { id, on }),
  moveRule: (id, to) => invoke("move_rule", { id, to }),
  choosePath: (folder) => invoke("choose_path", { folder }),
  waiting: () => invoke("waiting"),
  pausedMessage: (id) => invoke("paused_message", { id }),
  resume: (id, edits) => invoke("resume", { id, edits }),
  resumeAll: () => invoke("resume_all"),
  decide: (id, allow) => invoke("decide", { id, allow }),
  askAttention: () => invoke("ask_attention"),
};

/** In a browser, during development and in demo builds, invented traffic takes the place of the real one. */
export async function connect(): Promise<Backend> {
  const params = new URLSearchParams(location.search);
  const canInvent = import.meta.env.DEV || import.meta.env.MODE === "demo";
  if (canInvent && (!isTauri() || params.has("demo"))) {
    return (await import("./demo")).demo(params);
  }
  return tauri;
}
