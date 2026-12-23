import {
  createContext, type MouseEvent, type ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState,
} from "react";
import { ContextMenu, type Entry, type Point } from "./Menu";

interface Message {
  id: number;
  text: string;
  /** Something the user may want to do about it. */
  action: [label: string, work: () => void] | undefined;
}

export interface Ui {
  /** Tell something that needs no answer. */
  say(text: string, action?: Message["action"]): void;
  menu(at: Point | MouseEvent, items: Entry[]): void;
}

const Context = createContext<Ui>({ say: () => {}, menu: () => {} });
export const useUi = () => useContext(Context);

const SHORT = 2500;
const LONG = 8000;

/** Short messages and context menus, for the whole window. */
export function UiProvider({ children }: { children: ReactNode }) {
  const [message, setMessage] = useState<Message | null>(null);
  const [menu, setMenu] = useState<{ id: number; at: Point; items: Entry[] } | null>(null);
  const last = useRef(0);

  const ui = useMemo<Ui>(
    () => ({
      say: (text, action) => setMessage({ id: ++last.current, text, action }),
      menu: (at, items) => {
        let point: Point = at as Point;
        if ("preventDefault" in at) {
          at.preventDefault();
          point = { x: at.clientX, y: at.clientY };
        }
        setMenu({ id: ++last.current, at: point, items });
      },
    }),
    [],
  );

  // The menu of a web page offers to reload it. Texts keep theirs.
  useEffect(() => {
    const onMenu = (event: Event) => {
      const isText = (event.target as Element).closest?.("input, textarea, .cm-editor, pre");
      if (!isText && !getSelection()?.toString()) event.preventDefault();
    };
    window.addEventListener("contextmenu", onMenu);
    return () => window.removeEventListener("contextmenu", onMenu);
  }, []);

  const closeMenu = useCallback(() => setMenu(null), []);
  return (
    <Context value={ui}>
      {children}
      {menu && <ContextMenu key={menu.id} at={menu.at} items={menu.items} onClose={closeMenu} />}
      <div className="toasts" role="status">
        {message && (
          <Toast key={message.id} message={message} onEnd={() => setMessage(null)} />
        )}
      </div>
    </Context>
  );
}

function Toast({ message, onEnd }: { message: Message; onEnd(): void }) {
  const [held, setHeld] = useState(false);
  const { text, action } = message;
  useEffect(() => {
    if (held) return;
    const timer = setTimeout(onEnd, action ? LONG : SHORT);
    return () => clearTimeout(timer);
    // Another message comes with another key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [held]);
  return (
    <div
      className="toast"
      onMouseEnter={() => setHeld(true)}
      onMouseLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      <span>{text}</span>
      {action && (
        <button
          type="button"
          onClick={() => {
            onEnd();
            action[1]();
          }}
        >
          {action[0]}
        </button>
      )}
    </div>
  );
}
