import { useEffect, useRef, useState } from "react";
import type { Backend, Paused, PausedEdits, PausedMessage } from "./api";
import { formatHeaders, keepBreaks, parseHeaders } from "./format";

interface Props {
  backend: Backend;
  /** Everything that waits, oldest first. */
  waiting: Paused[];
  /** Start with this one. */
  first: number;
  onClose(): void;
}

/** Shows messages at breakpoints, one after the other. */
export function PausedDialog({ backend, waiting, first, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [id, setId] = useState(first);
  // It disappears from the list if the application gives up.
  const [known, setKnown] = useState(waiting);
  const paused = waiting.find((p) => p.id === id) ?? known.find((p) => p.id === id);
  const others = waiting.filter((p) => p.id !== id);

  useEffect(() => dialog.current?.showModal(), []);

  const next = () => {
    const [other] = others;
    if (!other) return onClose();
    setKnown(others);
    setId(other.id);
  };

  return (
    <dialog ref={dialog} className="composer" onClose={onClose} aria-label="Breakpoint">
      {paused && (
        <Message
          key={paused.id}
          backend={backend}
          paused={paused}
          gone={!waiting.some((p) => p.id === paused.id)}
          others={others.length}
          onDone={next}
          onClose={onClose}
        />
      )}
    </dialog>
  );
}

interface MessageProps {
  backend: Backend;
  paused: Paused;
  gone: boolean;
  others: number;
  onDone(): void;
  onClose(): void;
}

function Message({ backend, paused, gone, others, onDone, onClose }: MessageProps) {
  const [original, setOriginal] = useState<PausedMessage | null>(null);
  const [headers, setHeaders] = useState("");
  const [edits, setEdits] = useState<PausedEdits>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    backend.pausedMessage(paused.id).then(
      (message) => {
        setOriginal(message);
        setHeaders(formatHeaders(message.headers));
      },
      (reason) => setError(String(reason)),
    );
  }, [backend, paused.id]);

  const parsed = parseHeaders(headers);
  const change = (part: PausedEdits) => setEdits({ ...edits, ...part });

  const resume = async (go: boolean) => {
    if (busy || !original || (go && parsed.wrong !== null)) return;
    setBusy(true);
    setError(null);
    const all = { ...edits };
    // Headers that are not text would not survive being shown.
    if (headers !== formatHeaders(original.headers)) all.headers = parsed.headers;
    try {
      await backend.resume(paused.id, go ? all : null);
      onDone();
    } catch (reason) {
      setError(String(reason));
      setBusy(false);
    }
  };

  const body = original?.body ?? null;
  const status = edits.status ?? original?.status ?? 0;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void resume(true);
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void resume(true);
      }}
    >
      <h1>
        {paused.response ? "Response" : "Request"} at {paused.rule}
      </h1>
      {original && (
        <>
          {paused.response ? (
            <>
              <p>
                <b>{paused.method}</b> <code>{paused.url}</code>
              </p>
              <label>
                Status
                <input
                  inputMode="numeric"
                  value={status || ""}
                  onChange={(event) =>
                    change({ status: Number(event.target.value.replace(/\D/g, "").slice(0, 3)) })
                  }
                />
              </label>
            </>
          ) : (
            <div className="address">
              <input
                aria-label="Method"
                spellCheck={false}
                value={edits.method ?? paused.method}
                onChange={(event) => change({ method: event.target.value.toUpperCase() })}
              />
              <input
                aria-label="URL"
                spellCheck={false}
                value={edits.url ?? paused.url}
                onChange={(event) => change({ url: event.target.value })}
              />
            </div>
          )}
          <label>
            Headers
            <textarea
              rows={8}
              spellCheck={false}
              aria-invalid={parsed.wrong !== null}
              value={headers}
              onChange={(event) => setHeaders(event.target.value)}
            />
          </label>
          {parsed.wrong !== null && (
            <p className="hint">
              Line {parsed.wrong} needs a name and a colon, such as Accept: text/html
            </p>
          )}
          {body === null ? (
            <p>The body is binary or very large, so it stays as it is.</p>
          ) : (
            <label>
              Body
              <textarea
                rows={10}
                spellCheck={false}
                value={edits.body ?? body}
                onChange={(event) => 
                  change({ body: keepBreaks(event.target.value, edits.body ?? body, body) })
                }
              />
            </label>
          )}
        </>
      )}
      {(error || gone) && (
        <p className="error" role="alert">
          {gone ? "The application is no longer waiting for this." : error}
        </p>
      )}
      <footer>
        <button
          type="button"
          disabled={busy || gone || !original}
          title="The application gets an error"
          onClick={() => void resume(false)}
        >
          Stop
        </button>
        <span className="spacer" />
        {others > 0 && <small>{others === 1 ? "1 more waits" : `${others} more wait`}</small>}
        <button type="button" onClick={onClose}>
          Close
        </button>
        {gone && others > 0 ? (
          <button type="button" className="primary" onClick={onDone}>
            Next
          </button>
        ) : (
          <button className="primary" disabled={busy || gone || !original || parsed.wrong !== null}>
            Continue
          </button>
        )}
      </footer>
    </form>
  );
}
