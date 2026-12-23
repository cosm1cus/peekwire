import { useEffect, useRef, useState } from "react";
import type { Actions } from "./App";
import type { AiAction, AiSettings, Backend, Status, Summary } from "./api";
import { size, time } from "./format";
import { byApp, parseHosts } from "./hosts";
import { HostTree } from "./HostTree";

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status;
  /** Their apps and hosts can be chosen. */
  flows: readonly Summary[];
  /** Hosts to tick at once. Nothing is allowed before the user saves. */
  add: string[];
  onClose(): void;
}

export function AiDialog({ backend, actions, status, flows, add, onClose }: Props) {
  const { ai } = status;
  const dialog = useRef<HTMLDialogElement>(null);
  const [port, setPort] = useState(String(ai.port));
  const [allowed, setAllowed] = useState(() => [...new Set([...ai.hosts, ...add])].join("\n"));
  // The list does not move while the user works with it.
  const [apps] = useState(() => byApp(flows));
  const [log, setLog] = useState<AiAction[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    const read = () => void backend.aiLog().then(setLog);
    read();
    const timer = setInterval(read, 1000);
    return () => clearInterval(timer);
  }, [backend]);

  const list = parseHosts(allowed);
  const validPort = /^\d+$/.test(port) && Number(port) >= 1 && Number(port) <= 65535;
  const changed = list.join() !== ai.hosts.join() || Number(port) !== ai.port;

  // The notice of the window is behind this dialog.
  const apply = (settings: Partial<AiSettings>) =>
    actions.run(async () => {
      setError(null);
      const { enabled, port, hosts } = { ...ai, ...settings };
      await backend.setAi({ enabled, port, hosts }).catch((reason) => setError(String(reason)));
    });
  const save = (enabled: boolean) => apply({ enabled, port: Number(port), hosts: list });

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="AI access">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (validPort) void save(ai.enabled);
        }}
      >
        <div className="title">
          <h1>AI access</h1>
          <button
            type="button"
            className="switch"
            role="switch"
            aria-checked={ai.enabled}
            disabled={actions.busy || !validPort}
            onClick={() => void save(!ai.enabled)}
          >
            {ai.enabled ? "On" : "Off"} <i aria-hidden="true" />
          </button>
        </div>
        <p>
          An AI assistant on this computer can find requests, wait for them and explain failures.
          Before it sends a request or changes a rule, PeekWire asks you. Cookies, and tokens and
          passwords that PeekWire recognises, are hidden from it.
        </p>
        {(error ?? ai.error) && (
          <p className="error" role="alert">
            {error ?? ai.error}
          </p>
        )}
        <h2>What it may see</h2>
        <HostTree
          apps={apps}
          allowed={list}
          onChange={(hosts) => setAllowed(hosts.join("\n"))}
        />
        <p className="hint">
          Ticking an app adds the hosts it used so far. Requests of other apps to the same hosts
          become visible, too.
        </p>
        <label>
          Addresses and patterns
          <textarea
            rows={Math.min(Math.max(list.length, 2), 6)}
            spellCheck={false}
            placeholder={"api.example.com\n*.example.com"}
            value={allowed}
            onChange={(event) => setAllowed(event.target.value)}
          />
        </label>
        <p className="hint">
          {list.length === 0
            ? "Nothing is visible until you add a host."
            : list.includes("*")
              ? "* allows every host, including mail and banking. What the assistant reads usually goes to its provider."
              : "One per line. What the assistant reads usually goes to its provider."}
        </p>
        <details open={!validPort || undefined}>
          <summary>Advanced</summary>
          <label>
            Port
            <input
              inputMode="numeric"
              value={port}
              aria-invalid={!validPort}
              onChange={(event) => setPort(event.target.value)}
            />
          </label>
        </details>
        {ai.url && ai.token && <Connect backend={backend} url={ai.url} token={ai.token} />}
        {ai.url && (
          <p className="hint">
            The token lets a program read your traffic, so treat it like a password.{" "}
            <button
              type="button"
              disabled={actions.busy}
              onClick={() => void actions.run(() => backend.replaceAiToken())}
            >
              Replace the token
            </button>
          </p>
        )}
        {(ai.enabled || log.length > 0) && <Log log={log} />}
        <footer>
          {changed && <small role="status">Not saved yet.</small>}
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            Close
          </button>
          <button className="primary" disabled={!changed || !validPort || actions.busy}>
            Save
          </button>
        </footer>
      </form>
    </dialog>
  );
}

function Connect({ backend, url, token }: { backend: Backend; url: string; token: string }) {
  const [client, setClient] = useState<"claude" | "other">("claude");
  const [copied, setCopied] = useState(false);
  const header = `Bearer ${token}`;
  const text =
    client === "claude"
      ? `claude mcp add --transport http peekwire ${url} --header "Authorization: ${header}"`
      : JSON.stringify(
          { mcpServers: { peekwire: { type: "http", url, headers: { Authorization: header } } } },
          null,
          2,
        );
  const copy = async () => {
    await backend.copyText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  return (
    <>
      <h2>Connect</h2>
      <div className="modes connect-modes">
        <button
          type="button"
          aria-pressed={client === "claude"}
          onClick={() => setClient("claude")}
        >
          Claude Code
        </button>
        <button type="button" aria-pressed={client === "other"} onClick={() => setClient("other")}>
          Other assistants
        </button>
        <span className="spacer" />
        <button type="button" onClick={() => void copy()}>
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="command">{text.replace(token, `${token.slice(0, 4)}…`)}</pre>
      <p className="hint">
        {client === "claude"
          ? "Run it once in a terminal. Then ask, for example: which of my requests failed, and why?"
          : "Most assistants accept this in their MCP settings."}
      </p>
    </>
  );
}

function Log({ log }: { log: AiAction[] }) {
  return (
    <>
      <h2>What it asked for</h2>
      {log.length === 0 ? (
        <p className="hint">Nothing yet.</p>
      ) : (
        <ul className="log">
          {log.map((action, index) => (
            <li key={`${action.time} ${index}`} className={action.ok ? undefined : "refused"}>
              <time>{time(action.time)}</time>
              <b>{action.tool}</b>
              <code title={action.arguments}>{action.arguments}</code>
              <small title={action.client}>{size(action.size)}</small>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
