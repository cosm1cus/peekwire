import { useEffect, useRef } from "react";

interface Props {
  total: number;
  onClear(): void;
  onClose(): void;
}

export function ClearDialog({ total, onClear, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => dialog.current?.showModal(), []);
  return (
    <dialog ref={dialog} onClose={onClose} aria-label="Clear">
      <h1>Clear {total} requests?</h1>
      <p>They cannot be brought back unless you saved them.</p>
      <footer>
        <span className="spacer" />
        <button onClick={onClose}>Cancel</button>
        <button
          className="primary"
          onClick={() => {
            onClose();
            onClear();
          }}
        >
          Clear
        </button>
      </footer>
    </dialog>
  );
}
