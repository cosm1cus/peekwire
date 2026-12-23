import { type KeyboardEvent, useEffect, useRef, useState } from "react";

export type Item = [label: string, action: () => void];

interface Props {
  label: string;
  title?: string;
  /** `false` leaves an item out. */
  items: (Item | false | undefined)[];
}

/** A button that opens a short list of actions. */
export function Menu({ label, title, items }: Props) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLElement>("[role=menuitem]")?.focus();
    const onDown = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    return () => window.removeEventListener("pointerdown", onDown);
  }, [open]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (!open) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      button.current?.focus();
      return;
    }
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step === undefined) return;
    event.preventDefault();
    const all = [...root.current!.querySelectorAll<HTMLElement>("[role=menuitem]")];
    const next = all.indexOf(document.activeElement as HTMLElement) + step;
    all.at(next % all.length)?.focus();
  };

  return (
    <div className="menu" ref={root} onKeyDown={onKeyDown}>
      <button
        ref={button}
        title={title}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {label} <span aria-hidden="true">▾</span>
      </button>
      {open && (
        <div role="menu">
          {items.map(
            (item) =>
              item && (
                <button
                  key={item[0]}
                  role="menuitem"
                  onClick={() => {
                    setOpen(false);
                    item[1]();
                  }}
                >
                  {item[0]}
                </button>
              ),
          )}
        </div>
      )}
    </div>
  );
}
