import { useEffect, useRef, useState } from "react";
import type { Approval, Backend } from "./api";

interface Props {
  backend: Backend;
  approval: Approval;
  /** Decided, for example because a rule was saved. */
  onDecided(): void;
  /** Decide later. */
  onClose(): void;
}

/** Asks whether an AI client may do something. */
export function ApprovalDialog({ backend, approval, onDecided, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    dialog.current?.showModal();
    // It can appear while the user types, which must not press a button.
    heading.current?.focus();
  }, []);

  const decide = async (allow: boolean) => {
    setBusy(true);
    try {
      await backend.decide(approval.id, allow);
      onDecided();
    } catch (reason) {
      setError(String(reason));
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="An AI client asks">
      <h1 ref={heading} tabIndex={-1}>
        {approval.title}?
      </h1>
      <p>
        <b>{approval.client}</b> wants to do this. Nothing happens until you allow it.
      </p>
      {approval.warning && <p className="warning">{approval.warning}</p>}
      <pre className="command details" tabIndex={0}>
        {approval.details}
      </pre>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <footer>
        <button onClick={onClose}>Decide later</button>
        <span className="spacer" />
        <button disabled={busy} onClick={() => void decide(false)}>
          Deny
        </button>
        <button className="primary" disabled={busy} onClick={() => void decide(true)}>
          Allow
        </button>
      </footer>
    </dialog>
  );
}
