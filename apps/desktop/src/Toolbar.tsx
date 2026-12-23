import type { RefObject } from "react";
import type { Actions } from "./App";
import type { Backend, Rules, Status, Trust } from "./api";
import type { Category, Query } from "./filter";
import { type Entry, Menu } from "./Menu";

const CATEGORIES: [Category, string][] = [
  ["all", "All"],
  ["api", "API"],
  ["page", "Page"],
  ["media", "Media"],
  ["socket", "WebSocket"],
  ["failed", "Failed"],
];

const FILTER_HELP = `Every word must be found somewhere in the row.
-word leaves rows out.
status:4xx  method:post  host:  path:  app:  type:  op:  look at one column.
host:=example.com leaves out api.example.com.`;

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status | null;
  trust: Trust | null;
  rules: Rules | null;
  query: Query;
  onQuery(query: Query): void;
  filterInput: RefObject<HTMLInputElement | null>;
  onSettings(): void;
  onClear(): void;
  onOpen(): void;
  onSave(): void;
  onCompose(): void;
  onAi(): void;
  onRules(): void;
  onPhones(): void;
  /** Programs to start, and what starts them. */
  programs: Entry[];
  /** Running programs are captured. */
  capturing: boolean;
  onCapture(): void;
}

export function Toolbar(props: Props) {
  const { backend, actions, status, trust, query, onQuery } = props;
  const paused = status?.paused ?? false;
  const on = status?.systemProxy ?? false;
  const rules = props.rules?.enabled ? props.rules.rules.filter((rule) => rule.enabled).length : 0;
  return (
    <header className="toolbar">
      <button
        className={paused ? "record" : "record recording"}
        aria-pressed={!paused}
        title={paused ? "Record new requests" : "Stop recording. Traffic keeps flowing."}
        onClick={() => void actions.run(() => backend.setPaused(!paused))}
      >
        <i aria-hidden="true" />
        {paused ? "Paused" : "Recording"}
      </button>
      <button onClick={props.onClear}>Clear</button>
      <Menu
        label="File"
        items={[
          ["Open…", props.onOpen],
          ["Save…", props.onSave],
        ]}
      />
      <button onClick={props.onCompose} title="Write a request and send it, or paste a cURL command">
        New request
      </button>
      <Menu
        label="Start"
        title="Start a program that goes through PeekWire. The rest of the computer does not."
        items={props.programs}
      />
      <input
        ref={props.filterInput}
        type="search"
        className="filter"
        placeholder="Filter, e.g. status:4xx"
        title={FILTER_HELP}
        aria-label="Filter"
        spellCheck={false}
        value={query.text}
        onChange={(event) => onQuery({ ...query, text: event.target.value })}
      />
      <div className="segments" role="group" aria-label="Kind of traffic">
        {CATEGORIES.map(([category, name]) => (
          <button
            key={category}
            aria-pressed={query.category === category}
            onClick={() => onQuery({ ...query, category })}
          >
            {name}
          </button>
        ))}
      </div>
      <div className="controls">
        {trust === "untrusted" && (
          <button className="warn" onClick={props.onSettings}>
            Certificate not trusted
          </button>
        )}
        {props.capturing && (
          <button
            className="ai on"
            title="Chosen programs go through PeekWire"
            onClick={props.onCapture}
          >
            <i aria-hidden="true" />
            Programs
          </button>
        )}
        <button
          className={rules > 0 ? "ai on" : "ai"}
          title="Block, map, rewrite, script, stop or slow down requests"
          onClick={props.onRules}
        >
          <i aria-hidden="true" />
          Rules{rules > 0 && ` ${rules}`}
        </button>
        <button
          className={status?.network ? "ai on" : "ai"}
          title="See the traffic of phones and other devices"
          onClick={props.onPhones}
        >
          <i aria-hidden="true" />
          Phones
        </button>
        <button
          className={status?.ai.url ? "ai on" : "ai"}
          title="Let an AI assistant work with the recorded traffic"
          onClick={props.onAi}
        >
          <i aria-hidden="true" />
          AI access
        </button>
        <button
          className="switch"
          role="switch"
          aria-checked={on}
          disabled={actions.busy || !status?.address || !status.systemProxySupported}
          title={
            status?.systemProxySupported === false
              ? "This desktop has no proxy setting that PeekWire can change"
              : "Send the traffic of this computer through PeekWire"
          }
          onClick={() => void actions.run(() => backend.setSystemProxy(!on))}
        >
          System proxy <i aria-hidden="true" />
        </button>
        <button
          onClick={props.onSettings}
          title={status?.upstream ? `Settings. Goes through ${status.upstream}` : "Settings"}
        >
          <code>{status?.address ?? "not running"}</code>
        </button>
      </div>
    </header>
  );
}
