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
  responseVersion: string;
  responseHeaders: [string, string][];
  responseBody: BodyInfo;
  server: {
    address: string | null;
    tlsVersion: string | null;
    cipher: string | null;
    reused: boolean;
  } | null;
  phases: Record<PhaseName, number | null>;
  messagesEvicted: number;
  tunnel: "bypassed" | "rejected" | "notHttp" | null;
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

export interface Opened {
  count: number;
  first: number | null;
  damaged: boolean;
}

export interface Status {
  version: string;
  address: string | null;
  error: string | null;
  port: number;
  paused: boolean;
  bypass: string[];
  rejected: RejectedHost[];
  ai: AiSettings & { url: string | null; token: string | null; error: string | null };
  systemProxy: boolean;
  systemProxySupported: boolean;
  certificatePath: string;
}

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
  messages(id: number, skip: number): Promise<Message[]>;
  clear(): Promise<void>;
  setPaused(paused: boolean): Promise<void>;
  status(): Promise<Status>;
  certificateTrust(): Promise<Trust>;
  setSystemProxy(on: boolean): Promise<void>;
  installCertificate(): Promise<void>;
  removeCertificate(): Promise<void>;
  setBypass(hosts: string[]): Promise<void>;
  setPort(port: number): Promise<void>;
  decryptAgain(rejected: RejectedHost): Promise<void>;
  setAi(settings: AiSettings): Promise<void>;
  replaceAiToken(): Promise<void>;
  aiLog(): Promise<AiAction[]>;
  /** These two return the id of the new request. */
  repeat(id: number): Promise<number>;
  send(request: Outgoing): Promise<number>;
  draft(id: number): Promise<Draft>;
  copyCurl(id: number, powerShell: boolean): Promise<void>;
  /** `null` if the user chose no file. */
  saveTraffic(saving: Saving): Promise<number | null>;
  openTraffic(): Promise<Opened | null>;
}

const NOTES: BodyNote[] = ["whole", "cut", "damaged", "encoded"];

const tauri: Backend = {
  changes: (revision) => invoke("changes", { revision }),
  flow: (id) => invoke("flow", { id }),
  async body(id, request, limit) {
    const reply = new Uint8Array(await invoke<ArrayBuffer>("body", { id, request, limit }));
    return { note: NOTES[reply[0] ?? 0] ?? "whole", data: reply.subarray(1) };
  },
  messages: (id, skip) => invoke("messages", { id, skip }),
  clear: () => invoke("clear"),
  setPaused: (paused) => invoke("set_paused", { paused }),
  status: () => invoke("status"),
  certificateTrust: () => invoke("certificate_trust"),
  setSystemProxy: (on) => invoke("set_system_proxy", { on }),
  installCertificate: () => invoke("install_certificate"),
  removeCertificate: () => invoke("remove_certificate"),
  setBypass: (hosts) => invoke("set_bypass", { hosts }),
  setPort: (port) => invoke("set_port", { port }),
  decryptAgain: ({ host, app }) => invoke("decrypt_again", { host, appName: app }),
  setAi: ({ enabled, port, hosts }) => invoke("set_ai", { settings: { enabled, port, hosts } }),
  replaceAiToken: () => invoke("replace_ai_token"),
  aiLog: () => invoke("ai_log"),
  repeat: (id) => invoke("repeat", { id }),
  send: (request) => invoke("send", { request }),
  draft: (id) => invoke("draft", { id }),
  copyCurl: (id, powerShell) => invoke("copy_curl", { id, powerShell }),
  saveTraffic: (saving) => invoke("save_traffic", { saving }),
  openTraffic: () => invoke("open_traffic"),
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
