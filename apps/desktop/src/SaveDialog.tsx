import { useEffect, useRef, useState } from "react";
import type { Saving, Summary } from "./api";

interface Props {
  total: number;
  rows: Summary[];
  /** More than one, if the user chose some. */
  selected: number[];
  onSave(saving: Saving): void;
  onClose(): void;
}

export function SaveDialog({ total, rows, selected, onSave, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [format, setFormat] = useState<Saving["format"]>("session");
  // Traffic goes on, but what was chosen here must not change any more.
  const [shown] = useState(rows);
  const [chosen] = useState(selected);
  const isFiltered = shown.length < total;
  const [which, setWhich] = useState<"chosen" | "shown" | "all">(
    chosen.length > 0 ? "chosen" : isFiltered ? "shown" : "all",
  );
  const ids = which === "chosen" ? chosen : which === "shown" ? shown.map((flow) => flow.id) : null;
  const [hideSecrets, setHideSecrets] = useState(true);

  useEffect(() => dialog.current?.showModal(), []);

  return (
    <dialog ref={dialog} onClose={onClose} aria-label="Save">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          onClose();
          onSave({ format, ids: ids && [...ids].sort((a, b) => a - b), hideSecrets });
        }}
      >
        <h1>Save traffic</h1>
        <fieldset>
          <legend>Format</legend>
          <label className="check">
            <input
              type="radio"
              name="format"
              checked={format === "session"}
              onChange={() => setFormat("session")}
            />
            <span>
              PeekWire session
              <small>Everything, exactly as it was recorded</small>
            </span>
          </label>
          <label className="check">
            <input
              type="radio"
              name="format"
              checked={format === "har"}
              onChange={() => setFormat("har")}
            />
            <span>
              HAR
              <small>For browsers and other tools. Holds only HTTP and WebSocket requests</small>
            </span>
          </label>
        </fieldset>
        {(isFiltered || chosen.length > 0) && (
          <fieldset>
            <legend>Requests</legend>
            {chosen.length > 0 && (
              <label className="check">
                <input
                  type="radio"
                  checked={which === "chosen"}
                  onChange={() => setWhich("chosen")}
                />
                {chosen.length === 1 ? "The one you selected" : `The ${chosen.length} selected`}
              </label>
            )}
            {isFiltered && (
              <label className="check">
                <input
                  type="radio"
                  checked={which === "shown"}
                  onChange={() => setWhich("shown")}
                />
                The {shown.length} that match the filter
              </label>
            )}
            <label className="check">
              <input type="radio" checked={which === "all"} onChange={() => setWhich("all")} />
              All {total}
            </label>
          </fieldset>
        )}
        <label className="check">
          <input
            type="checkbox"
            checked={hideSecrets}
            onChange={(event) => setHideSecrets(event.target.checked)}
          />
          <span>
            Hide tokens, cookies and passwords
            <small>
              {hideSecrets
                ? "Found by their names. Look through the file before you share it."
                : "Whoever gets this file may be able to use your accounts."}
            </small>
          </span>
        </label>
        <footer>
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" disabled={total === 0 || ids?.length === 0}>
            Choose a place…
          </button>
        </footer>
      </form>
    </dialog>
  );
}
