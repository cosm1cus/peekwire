import { type ClipboardEvent, useEffect, useRef, useState } from "react";
import type { Backend, Draft } from "./api";
import { type FromCurl, parseCurl } from "./curl";
import { formatHeaders, keepBreaks, parseHeaders } from "./format";

interface Props {
  backend: Backend;
  /** Start from this recorded request. */
  from: number | null;
  /** Start from what was pasted. */
  pasted: FromCurl | null;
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

export function Composer({ backend, from, pasted, onSent, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<Draft | null>(
    from === null ? (pasted?.draft ?? lastNew) : null,
  );
  /** The body before it was edited. */
  const [original, setOriginal] = useState(draft?.body ?? "");
  const [headers, setHeaders] = useState(() => formatHeaders(draft?.headers ?? []));
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);

  /** What was filled in from a cURL command, and what was there before. */
  const [filled, setFilled] = useState<{ found: FromCurl; before: Draft | null } | null>(
    pasted && { found: pasted, before: null },
  );
  const [problem, setProblem] = useState<string | null>(null);
  const url = useRef<HTMLInputElement>(null);

  useEffect(() => dialog.current?.showModal(), []);
  // The dialog itself would choose the first field, which is hardly ever changed.
  const isReady = draft !== null;
  useEffect(() => {
    if (!isReady) return;
    url.current?.focus();
    url.current?.select();
  }, [isReady]);
  useEffect(() => {
    if (from === null) return;
    backend.draft(from).then(
      (found) => {
        setDraft(found);
        setOriginal(found.body ?? "");
        setHeaders(formatHeaders(found.headers));
      },
      (reason) => setError(String(reason)),
    );
  }, [backend, from]);

  const parsed = parseHeaders(headers);
  const change = (part: Partial<Draft>) => draft && setDraft({ ...draft, ...part });

  const fill = (next: Draft) => {
    setDraft(next);
    setOriginal(next.body ?? "");
    setHeaders(formatHeaders(next.headers));
  };
  const onPaste = (event: ClipboardEvent) => {
    const text = event.clipboardData.getData("text/plain");
    setProblem(null);
    if (!draft || !/^\s*(\$\s+)?curl(\.exe)?\s/i.test(text)) return;
    event.preventDefault();
    const found = parseCurl(text);
    if (!found) {
      setProblem("This cURL command could not be read.");
      return;
    }
    setFilled({ found, before: { ...draft, headers: parsed.headers } });
    fill(found.draft);
  };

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
                ref={url}
                aria-label="URL"
                placeholder="An address, or a whole cURL command"
                spellCheck={false}
                onPaste={onPaste}
                value={draft.url}
                onChange={(event) => change({ url: event.target.value })}
              />
            </div>
            {problem && <p className="error" role="alert">{problem}</p>}
            {filled && (
              <p className="filled" role="status">
                {[
                  "Filled in from what you pasted.",
                  filled.found.left.length > 0 && `Left out: ${filled.found.left.join(", ")}.`,
                  filled.found.file &&
                    "The command reads its body from a file. Paste the content into Body.",
                ]
                  .filter(Boolean)
                  .join(" ")}{" "}
                {filled.before && (
                  <button
                    type="button"
                    onClick={() => {
                      fill(filled.before!);
                      setFilled(null);
                    }}
                  >
                    Undo
                  </button>
                )}
              </p>
            )}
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
                  onChange={(event) =>
                    change({ body: keepBreaks(event.target.value, draft.body ?? "", original) })
                  }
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
