import { useEffect, useRef, useState } from "react";
import type { Backend, Draft } from "./api";
import { formatHeaders, parseHeaders } from "./format";

interface Props {
  backend: Backend;
  /** Start from this recorded request. */
  from: number | null;
  onSent(id: number): void;
  onClose(): void;
}

const NEW: Draft = {
  method: "GET",
  url: "https://",
  headers: [["Accept", "*/*"]],
  body: "",
  http1Only: false,
};
const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/** Kept while the window is open, so that closing by accident loses nothing. */
let lastNew = NEW;

export function Composer({ backend, from, onSent, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<Draft | null>(from === null ? lastNew : null);
  const [headers, setHeaders] = useState(() => formatHeaders(draft?.headers ?? []));
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);

  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    if (from === null) return;
    backend.draft(from).then(
      (found) => {
        setDraft(found);
        setHeaders(formatHeaders(found.headers));
      },
      (reason) => setError(String(reason)),
    );
  }, [backend, from]);

  const parsed = parseHeaders(headers);
  const change = (part: Partial<Draft>) => draft && setDraft({ ...draft, ...part });

  const close = () => {
    if (from === null && draft) {
      lastNew = { ...draft, headers: parsed.headers };
    }
    onClose();
  };

  const send = async () => {
    if (!draft || parsed.wrong !== null || sending) return;
    setSending(true);
    setError(null);
    try {
      const id = await backend.send({
        ...draft,
        headers: parsed.headers,
        body: draft.body ?? "",
        bodyOf: draft.body === null ? from : null,
      });
      onSent(id);
      close();
    } catch (reason) {
      setError(String(reason));
      setSending(false);
    }
  };

  return (
    <dialog ref={dialog} className="composer" onClose={close} aria-label="Request">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void send();
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void send();
        }}
      >
        <h1>{from === null ? "New request" : "Edit and send"}</h1>
        {draft && (
          <>
            <div className="address">
              <input
                aria-label="Method"
                list="methods"
                spellCheck={false}
                value={draft.method}
                onChange={(event) => change({ method: event.target.value.toUpperCase() })}
              />
              <datalist id="methods">
                {METHODS.map((method) => (
                  <option key={method} value={method} />
                ))}
              </datalist>
              <input
                aria-label="URL"
                spellCheck={false}
                autoFocus
                value={draft.url}
                onChange={(event) => change({ url: event.target.value })}
              />
            </div>
            <label>
              Headers
              <textarea
                rows={7}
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
            {draft.body === null ? (
              <p>The body is binary or very large, so it is sent as it was recorded.</p>
            ) : (
              <label>
                Body
                <textarea
                  rows={9}
                  spellCheck={false}
                  value={draft.body}
                  onChange={(event) => change({ body: event.target.value })}
                />
              </label>
            )}
            <label className="check">
              <input
                type="checkbox"
                checked={draft.http1Only}
                onChange={(event) => change({ http1Only: event.target.checked })}
              />
              Use HTTP/1.1, which keeps the case of the headers
            </label>
          </>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <footer>
          <small>The length of the body is worked out for you.</small>
          <span className="spacer" />
          <button type="button" onClick={close}>
            Cancel
          </button>
          <button className="primary" disabled={!draft || parsed.wrong !== null || sending}>
            {sending ? "Sending…" : "Send"}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
