import { type ReactNode, useEffect, useRef, useState } from "react";
import type { Backend, ServerEvent, Special } from "./api";
import { Code } from "./BodyView";
import { prettyJson, size } from "./format";
import { useRows } from "./useRows";

export const SPECIAL_NAMES: Record<Special["kind"], string> = {
  graphQl: "GraphQL",
  events: "Events",
  messages: "Messages",
};

interface Props {
  backend: Backend;
  special: Special;
  /** The type the user chose for the messages. */
  chosen: string | null;
  onChoose(type: string | null): void;
}

/** A body of a known protocol, taken apart. */
export function SpecialView({ backend, special, chosen, onChoose }: Props) {
  switch (special.kind) {
    case "graphQl":
      return <GraphQl operations={special.operations} />;
    case "events":
      return (
        <>
          {special.more && (
            <p className="body-note">The first {special.events.length} events.</p>
          )}
          <Items
            empty="There are no events yet."
            items={special.events.map((event) => ({
              label: event.event ?? "message",
              preview: event.data,
              size: new Blob([event.data]).size,
              content: <EventContent event={event} />,
            }))}
          />
        </>
      );
    case "messages":
      return (
        <>
          {(special.choose || chosen !== null) && (
            <ChooseType backend={backend} chosen={chosen} onChoose={onChoose} />
          )}
          {special.cut && <p className="body-note">The rest of the messages is missing.</p>}
          <Items
            empty="There are no messages."
            items={special.messages.map((message) => ({
              label: message.typeName?.split(".").at(-1) ?? "",
              preview: message.text.replace(/\s+/g, " ") || (message.note ?? "empty"),
              size: message.size,
              content: (
                <>
                  {message.note && <p className="body-note">{message.note}</p>}
                  {message.text ? (
                    <Code text={message.text} mime={message.isJson ? "application/json" : ""} />
                  ) : (
                    !message.note && <p className="empty">This message is empty.</p>
                  )}
                </>
              ),
            }))}
          />
          {special.trailers.length > 0 && (
            <pre className="body-note">
              {special.trailers.map(([name, value]) => `${name}: ${value}`).join("\n")}
            </pre>
          )}
        </>
      );
  }
}

function EventContent({ event }: { event: ServerEvent }) {
  const pretty = /^\s*[[{]/.test(event.data) ? prettyJson(event.data) : null;
  return (
    <>
      {(event.id || event.unfinished) && (
        <p className="body-note">
          {[event.id && `Id ${event.id}.`, event.unfinished && "The end has not arrived."]
            .filter(Boolean)
            .join(" ")}
        </p>
      )}
      <Code text={pretty ?? event.data} mime={pretty === null ? "" : "application/json"} />
    </>
  );
}

type Operations = Extract<Special, { kind: "graphQl" }>["operations"];

function GraphQl({ operations }: { operations: Operations }) {
  const [index, setIndex] = useState(0);
  const operation = operations[Math.min(index, operations.length - 1)]!;
  const hasVariables =
    typeof operation.variables === "object" &&
    operation.variables !== null &&
    Object.keys(operation.variables).length > 0;
  return (
    <>
      {operations.length > 1 && (
        <p className="body-note">
          <select
            aria-label="Operation"
            value={index}
            onChange={(event) => setIndex(Number(event.target.value))}
          >
            {operations.map((one, i) => (
              <option key={i} value={i}>
                {i + 1}. {one.kind ?? "stored query"} {one.name}
              </option>
            ))}
          </select>{" "}
          {operations.length} operations were sent at once.
        </p>
      )}
      {operation.query === null ? (
        <p className="body-note">Only the hash of the query was sent (a persisted query).</p>
      ) : (
        <Code text={operation.query} mime="" />
      )}
      {hasVariables && (
        <>
          <p className="body-note">Variables</p>
          <Code text={JSON.stringify(operation.variables, null, 2)} mime="application/json" />
        </>
      )}
    </>
  );
}

function ChooseType({
  backend,
  chosen,
  onChoose,
}: Pick<Props, "backend" | "chosen" | "onChoose">) {
  const [types, setTypes] = useState<string[]>([]);
  useEffect(() => void backend.messageTypes().then(setTypes), [backend]);
  if (types.length === 0) {
    return (
      <p className="body-note">
        Names of fields are unknown. Add your .proto files under Settings, Protobuf.
      </p>
    );
  }
  return (
    <p className="body-note">
      <label>
        Type{" "}
        <select value={chosen ?? ""} onChange={(event) => onChoose(event.target.value || null)}>
          <option value="">Unknown</option>
          {types.map((type) => (
            <option key={type}>{type}</option>
          ))}
        </select>
      </label>
    </p>
  );
}

const ROW_HEIGHT = 24;

interface Item {
  label: string;
  preview: string;
  size: number;
  content: ReactNode;
}

/** A list, and the chosen item in full. A single item needs no list. */
function Items({ items, empty }: { items: Item[]; empty: string }) {
  if (items.length === 0) return <p className="empty">{empty}</p>;
  if (items.length === 1) return <div className="body">{items[0]!.content}</div>;
  return <List items={items} />;
}

/** On its own, because the rows in view are worked out when it appears. */
function List({ items }: { items: Item[] }) {
  const [chosen, setChosen] = useState<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const rows = useRows(scroller, items.length, ROW_HEIGHT);
  const item = chosen === null ? undefined : items[chosen];
  return (
    <div className="messages">
      <div className="message-list" ref={scroller} tabIndex={0}>
        <div style={{ height: rows.total, position: "relative" }}>
          {rows.indexes.map((index) => {
            const row = items[index]!;
            return (
              <button
                key={index}
                aria-pressed={index === chosen}
                style={{ transform: `translateY(${rows.top(index)}px)` }}
                onClick={() => setChosen(index === chosen ? null : index)}
              >
                <small>{index + 1}</small>
                {row.label && <b>{row.label}</b>}
                <span>{row.preview.slice(0, 300)}</span>
                <small>{size(row.size)}</small>
              </button>
            );
          })}
        </div>
      </div>
      {item && (
        <div className="body" key={chosen}>
          {item.content}
        </div>
      )}
    </div>
  );
}
