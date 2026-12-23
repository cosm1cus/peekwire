import { useEffect, useRef, useState } from "react";
import type { Actions } from "./App";
import type { Backend, Status } from "./api";
import { UNKNOWN_APP } from "./filter";
import type { Group } from "./traffic";

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status;
  /** Those with recorded traffic. */
  apps: Group[];
  /** `alone` says that the others are not decrypted. */
  onChoose(app: string, alone: boolean): void;
  /** For apps that ignore the system proxy, where that is possible. */
  onCapture: (() => void) | undefined;
  onClose(): void;
}

/** Choose the one app to look at. */
export function AppDialog({ backend, actions, status, apps, onChoose, onCapture, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [running, setRunning] = useState<string[]>([]);
  const [search, setSearch] = useState("");
  const [alone, setAlone] = useState(true);
  // The list does not move while the user reads it.
  const [seen] = useState(() =>
    apps.filter(({ name, count }) => name !== UNKNOWN_APP && count > 0).sort((a, b) => b.count - a.count),
  );
  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    void backend.runningApps().then(setRunning, () => setRunning([]));
  }, [backend]);

  const known = new Set(seen.map(({ name }) => name));
  const wanted = search.trim().toLowerCase();
  const all = [
    ...seen.map(({ name, count }) => ({ name, state: `${count} ${count === 1 ? "request" : "requests"}` })),
    ...running.filter((name) => !known.has(name)).map((name) => ({ name, state: "Not seen yet" })),
  ];
  const found = all.filter(({ name }) => name.toLowerCase().includes(wanted));

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="Look at one app">
      <div className="title">
        <h1>Look at one app</h1>
        <button
          className="switch"
          role="switch"
          aria-checked={status.systemProxy}
          disabled={actions.busy || !status.address || !status.systemProxySupported}
          onClick={() => void actions.run(() => backend.setSystemProxy(!status.systemProxy))}
        >
          System proxy <i aria-hidden="true" />
        </button>
      </div>
      <p>
        {status.systemProxy
          ? "Choose the app. PeekWire then shows only its requests and its hosts."
          : "Turn on the system proxy first. Without it, apps do not go through PeekWire."}
      </p>
      <label className="check">
        <input type="checkbox" checked={alone} onChange={(event) => setAlone(event.target.checked)} />
        <span>
          Leave all other apps alone
          <small>PeekWire passes them on without decrypting anything, so they work as usual.</small>
        </span>
      </label>
      <div className="find">
        <input
          type="search"
          aria-label="Find an app"
          placeholder="Find an app"
          spellCheck={false}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && found.length === 1) onChoose(found[0]!.name, alone);
          }}
        />
      </div>
      <ul className="entries running choose">
        {found.map(({ name, state }) => (
          <li key={name}>
            <button onClick={() => onChoose(name, alone)}>
              <span>{name}</span>
              <small>{state}</small>
            </button>
          </li>
        ))}
        {found.length === 0 && <li className="hint">No app with this name is running.</li>}
      </ul>
      <p className="hint">
        If the app is already open, quit it completely and open it again. Some apps ignore the
        system proxy.{" "}
        {onCapture ? (
          <button type="button" onClick={onCapture}>
            See those, too…
          </button>
        ) : (
          "PeekWire cannot see those on this system yet."
        )}
      </p>
      <footer>
        <span className="spacer" />
        <button onClick={onClose}>Close</button>
      </footer>
    </dialog>
  );
}
