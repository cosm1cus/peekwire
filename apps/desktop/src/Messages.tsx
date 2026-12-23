import { useEffect, useMemo, useRef, useState } from "react";
import type { Backend, FlowDetail, Message } from "./api";
import { ContentView } from "./BodyView";
import { duration, size } from "./format";
import { useRows } from "./useRows";

const ROW_HEIGHT = 24;

/** The messages of a WebSocket, and the chosen one in full. */
export function Messages({ backend, detail }: { backend: Backend; detail: FlowDetail }) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [chosen, setChosen] = useState<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const { id } = detail;
  /** The place after the last loaded message, counted from the start of the socket. */
  const [loaded, setLoaded] = useState(0);

  // Messages arrive in pieces. Each piece leads to the next until all are here.
  useEffect(() => {
    // Those that were removed since then still count.
    const next = Math.max(loaded, detail.messagesEvicted);
    if (next >= detail.messages) return;
    let current = true;
    void backend.messages(id, next).then((more) => {
      if (!current || more.length === 0) return;
      setMessages((known) => [...known, ...more]);
      setLoaded(next + more.length);
    });
    return () => {
      current = false;
    };
  }, [backend, id, detail.messages, detail.messagesEvicted, loaded]);

  const rows = useRows(scroller, messages.length, ROW_HEIGHT);
  const message = chosen === null ? undefined : messages[chosen];
  return (
    <div className="messages">
      {detail.messagesEvicted > 0 && (
        <p className="body-note">
          {detail.messagesEvicted} older messages were removed to free memory.
        </p>
      )}
      <div className="message-list" ref={scroller} tabIndex={0}>
        <div style={{ height: rows.total, position: "relative" }}>
          {rows.indexes.map((index) => {
            const row = messages[index]!;
            return (
              <button
                key={index}
                className={row.toServer ? "sent" : "received"}
                aria-pressed={index === chosen}
                style={{ transform: `translateY(${rows.top(index)}px)` }}
                onClick={() => setChosen(index === chosen ? null : index)}
              >
                <i aria-label={row.toServer ? "sent" : "received"}>{row.toServer ? "↑" : "↓"}</i>
                <span>{row.text?.slice(0, 300) ?? "binary"}</span>
                <small>{size(row.size)}</small>
                <small>{duration(row.at)}</small>
              </button>
            );
          })}
        </div>
      </div>
      {message && <MessageContent message={message} />}
    </div>
  );
}

function MessageContent({ message }: { message: Message }) {
  const data = useMemo(
    () =>
      message.text === null
        ? Uint8Array.from(message.bytes ?? [])
        : new TextEncoder().encode(message.text),
    [message],
  );
  return (
    <div className="body">
      {data.length < message.size && (
        <p className="body-note">
          The first {size(data.length)} of {size(message.size)}.
        </p>
      )}
      <ContentView data={data} mime="" />
    </div>
  );
}
