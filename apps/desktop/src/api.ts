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
}

export interface Message {
  toServer: boolean;
  text: string | null;
  bytes: number[] | null;
  size: number;
  at: number;
}

export interface Status {
  version: string;
  address: string | null;
  error: string | null;
  port: number;
  paused: boolean;
  bypass: string[];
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
