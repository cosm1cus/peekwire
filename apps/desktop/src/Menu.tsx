import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";

export interface ItemOptions {
  /** A shortcut, only to be shown. */
  keys?: string;
  disabled?: boolean;
  /** Makes it a check box. */
  checked?: boolean;
}

export type Item = [label: string, action: () => void, options?: ItemOptions];

/** `false` leaves an entry out, and a line separates groups. */
export type Entry = Item | "line" | false | null | undefined;

interface ItemsProps {
  items: Entry[];
  onClose(): void;
}

/** Arrow keys move, Escape closes. */
function Items({ items, onClose }: ItemsProps) {
  const root = useRef<HTMLDivElement>(null);
  const entries = () => [
    ...root.current!.querySelectorAll<HTMLElement>("[role^=menuitem]:not(:disabled)"),
  ];
  useEffect(() => entries()[0]?.focus({ preventScroll: true }), []);

  const onKeyDown = (event: KeyboardEvent) => {
    event.stopPropagation();
    if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      onClose();
      return;
    }
    const all = entries();
    const now = all.indexOf(document.activeElement as HTMLElement);
    const next = { ArrowDown: now + 1, ArrowUp: now - 1, Home: 0, End: -1 }[event.key];
    if (next === undefined || all.length === 0) return;
    event.preventDefault();
    all.at(next % all.length)?.focus();
  };

  // No line at the ends, and never two in a row.
  const shown = items.filter(Boolean) as (Item | "line")[];
  const tidy = shown.filter(
    (item, i) => item !== "line" || (i > 0 && i < shown.length - 1 && shown[i - 1] !== "line"),
  );
  return (
    <div role="menu" ref={root} onKeyDown={onKeyDown}>
      {tidy.map((item, index) => {
        if (item === "line") return <hr key={index} />;
        const [label, action, { keys, disabled, checked } = {}] = item;
        return (
          <button
            key={index}
            type="button"
            role={checked === undefined ? "menuitem" : "menuitemcheckbox"}
            aria-checked={checked}
            disabled={disabled}
            onClick={() => {
              onClose();
              action();
            }}
          >
            {checked !== undefined && <i aria-hidden="true">{checked ? "✓" : ""}</i>}
            <span>{label}</span>
            {keys && <small>{keys}</small>}
          </button>
        );
      })}
    </div>
  );
}

interface Props {
  label: string;
  title?: string;
  items: Entry[];
}

/** A button that opens a short list of actions. */
export function Menu({ label, title, items }: Props) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    return () => window.removeEventListener("pointerdown", onDown);
  }, [open]);

  return (
    <div className="menu" ref={root}>
      <button
        ref={button}
        type="button"
        title={title}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {label} <span aria-hidden="true">▾</span>
      </button>
      {open && (
        <Items
          items={items}
          onClose={() => {
            setOpen(false);
            button.current?.focus();
          }}
        />
      )}
    </div>
  );
}

export interface Point {
  x: number;
  y: number;
}

/** A list of actions where the user clicked. */
export function ContextMenu({ at, items, onClose }: ItemsProps & { at: Point }) {
  const root = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState(at);
  const [before] = useState(() => document.activeElement as HTMLElement | null);
  const close = () => {
    onClose();
    before?.focus({ preventScroll: true });
  };

  // Never beyond the edges of the window.
  useLayoutEffect(() => {
    const { width, height } = root.current!.getBoundingClientRect();
    setPlace({
      x: Math.max(4, at.x + width > innerWidth - 4 ? at.x - width : at.x),
      y: Math.max(4, Math.min(at.y, innerHeight - height - 4)),
    });
  }, [at]);

  useEffect(() => {
    const onDown = (event: Event) => {
      if (!root.current?.contains(event.target as Node)) onClose();
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("wheel", onDown, { capture: true, passive: true });
    window.addEventListener("resize", onClose);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("wheel", onDown, true);
      window.removeEventListener("resize", onClose);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);

  return (
    <div className="menu context" ref={root} style={{ left: place.x, top: place.y }}>
      <Items items={items} onClose={close} />
    </div>
  );
}
