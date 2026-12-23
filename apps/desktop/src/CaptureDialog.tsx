import { useCallback, useEffect, useRef, useState } from "react";
import type { Backend, Capture, Trust } from "./api";
import { sameProgram, toProgram } from "./programs";

interface Props {
  backend: Backend;
  trust: Trust | null;
  onClose(): void;
}

export function CaptureDialog({ backend, trust, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [capture, setCapture] = useState<Capture | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [search, setSearch] = useState("");
  /** Those chosen before. The list does not move while the user works with it. */
  const [first, setFirst] = useState<string[] | null>(null);

  const read = useCallback(
    () =>
      backend.capture().then(
        (found) => {
          setCapture(found);
          setFirst((before) => before ?? found.chosen);
        },
        (reason) => setError(String(reason)),
      ),
    [backend],
  );
  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    void read();
    const timer = setInterval(read, 2000);
    return () => clearInterval(timer);
  }, [read]);

  const apply = async (work: () => Promise<void>) => {
    setError(null);
    setBusy(true);
    await work().catch((reason) => setError(String(reason)));
    await read();
    setBusy(false);
  };

  const on = capture?.on ?? false;
  const chosen = capture?.chosen ?? [];
  const isFirst = (name: string) => first?.some((one) => sameProgram(one, name)) ?? false;
  const isChosen = (name: string) => chosen.some((one) => sameProgram(one, name));
  const choose = (name: string, wanted: boolean) =>
    apply(() =>
      backend.setCaptured([
        ...chosen.filter((one) => !sameProgram(one, name)),
        ...(wanted ? [name] : []),
      ]),
    );

  const running = capture?.running ?? [];
  const isRunning = (name: string) => running.some((one) => sameProgram(one.name, name));
  const closed = chosen.filter((name) => !isRunning(name));
  const programs = [
    ...closed.map((name) => ({ name, state: "Not running" })),
    ...running.filter(({ name }) => isFirst(name)),
    ...running.filter(({ name }) => !isFirst(name)),
  ].map((one) => ("state" in one ? one : { name: one.name, state: one.online ? "Online" : "" }));
  const found = programs.filter(({ name }) => name.toLowerCase().includes(search.trim().toLowerCase()));
  const typed = toProgram(search);
  const canAdd = typed !== null && !programs.some(({ name }) => sameProgram(name, typed));

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="Running programs">
      <div className="title">
        <h1>Running programs</h1>
        <button
          className="switch"
          role="switch"
          aria-checked={on}
          disabled={busy || capture === null || (!on && chosen.length === 0)}
          title={chosen.length === 0 ? "Choose a program first" : undefined}
          onClick={() => void apply(() => backend.setCapture(!on))}
        >
          {on ? "On" : "Off"} <i aria-hidden="true" />
        </button>
      </div>
      <p>
        See the traffic of programs that ignore the system proxy. Windows asks for your permission
        each time you turn this on. The other programs work as before.
      </p>
      {trust === "untrusted" && (
        <p className="warning">
          Trust the certificate in the settings first. Without it, the chosen programs lose their
          connections.
        </p>
      )}
      {(error ?? (!on && capture?.problem)) && (
        <p className="error" role="alert">
          {error ?? `It stopped: ${capture?.problem}`}
        </p>
      )}
      <form
        className="find"
        onSubmit={(event) => {
          event.preventDefault();
          if (canAdd) void choose(typed, true).then(() => setSearch(""));
        }}
      >
        <input
          type="search"
          aria-label="Find a program"
          placeholder="Find a program, or type its name, such as game.exe"
          spellCheck={false}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        {canAdd && <button disabled={busy}>Add {typed}</button>}
      </form>
      <ul className="entries running">
        {found.map(({ name, state }) => (
          <li key={name.toLowerCase()}>
            <label className="check">
              <input
                type="checkbox"
                checked={isChosen(name)}
                disabled={busy}
                onChange={(event) => void choose(name, event.target.checked)}
              />
              {name} <small>{state}</small>
            </label>
          </li>
        ))}
      </ul>
      {on && (
        <p role="status">
          Restart a program if it was already open: PeekWire sees only its new connections.
        </p>
      )}
      <p className="hint">
        Turning this on or off may interrupt connections for a moment. Programs that accept only
        their own certificate, such as those of many banks, cannot be read. While this is on, ping
        does not work.
      </p>
      <footer>
        <span className="spacer" />
        <button onClick={onClose}>Close</button>
      </footer>
    </dialog>
  );
}
