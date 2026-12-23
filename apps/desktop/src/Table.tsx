import { type KeyboardEvent, memo, useEffect, useLayoutEffect, useRef } from "react";
import type { Summary } from "./api";
import { appOf, isFailed, pathOf } from "./filter";
import { duration, size, time } from "./format";
import type { Sort, SortKey, View } from "./traffic";
import { useRows } from "./useRows";

const ROW_HEIGHT = 26;

const COLUMNS: { name: string; sort?: SortKey; end?: boolean }[] = [
  { name: "Time", sort: "id" },
  { name: "Status", sort: "status" },
  { name: "Method" },
  { name: "Host" },
  { name: "Path" },
  { name: "App" },
  { name: "Type" },
  { name: "Size", sort: "size", end: true },
  { name: "Duration", sort: "duration", end: true },
];

interface Props {
  view: View;
  selected: number | null;
  onSelect(id: number): void;
  /** What a click or Enter does instead of selecting. */
  onPick: ((id: number) => void) | undefined;
  onSort(sort: Sort): void;
  onReset(): void;
}

export function Table({ view, selected, onSelect, onPick, onSort, onReset }: Props) {
  const { rows, sort } = view;
  const scroller = useRef<HTMLDivElement>(null);
  /** New rows are followed while the end is in view, until one is chosen. */
  const atEnd = useRef(true);
  const { indexes, total, show } = useRows(scroller, rows.length, ROW_HEIGHT);

  const follow = sort.key === "id" && !sort.descending;
  useLayoutEffect(() => {
    if (follow && atEnd.current && rows.length > 0) {
      show(rows.length - 1);
    }
  }, [follow, rows.length, show]);

  // Opening the details makes the list shorter. Keep the chosen row in view.
  // A request that was just sent is chosen before it is in the list.
  const unseen = useRef<number | null>(null);
  useEffect(() => {
    unseen.current = selected;
  }, [selected]);
  useEffect(() => {
    if (unseen.current === null) return;
    const index = rows.findIndex((row) => row.id === unseen.current);
    if (index < 0) return;
    unseen.current = null;
    atEnd.current = false;
    requestAnimationFrame(() => show(index));
  }, [selected, rows, show]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Enter" && onPick && selected !== null) onPick(selected);
    const page = Math.floor((scroller.current?.clientHeight ?? 0) / ROW_HEIGHT) - 1;
    const steps: Record<string, number> = {
      ArrowUp: -1,
      ArrowDown: 1,
      PageUp: -page,
      PageDown: page,
      Home: -Infinity,
      End: Infinity,
    };
    const step = steps[event.key];
    if (step === undefined || rows.length === 0) return;
    event.preventDefault();
    const current = rows.findIndex((row) => row.id === selected);
    const next = Math.min(Math.max(current + step, 0), rows.length - 1);
    onSelect(rows[next]!.id);
  };

  return (
    <div className="table" role="grid" aria-rowcount={rows.length} aria-label="Requests">
      <div className="row head" role="row">
        {COLUMNS.map((column) => {
          const key = column.sort;
          const active = key !== undefined && sort.key === key;
          return (
            <div
              key={column.name}
              role="columnheader"
              className={column.end ? "end" : undefined}
              aria-sort={active ? (sort.descending ? "descending" : "ascending") : undefined}
            >
              {key ? (
                <button
                  onClick={() =>
                    onSort({ key, descending: active ? !sort.descending : key !== "id" })
                  }
                >
                  {column.name}
                  {active && <span aria-hidden="true">{sort.descending ? " ↓" : " ↑"}</span>}
                </button>
              ) : (
                column.name
              )}
            </div>
          );
        })}
      </div>
      <div
        ref={scroller}
        className="scroller"
        tabIndex={0}
        onKeyDown={onKeyDown}
        onScroll={({ currentTarget: t }) => {
          atEnd.current = t.scrollHeight - t.scrollTop - t.clientHeight < ROW_HEIGHT;
        }}
      >
        {rows.length === 0 && (
          <div className="empty">
            <p>None of the {view.total} requests match the filter.</p>
            <button onClick={onReset}>Show all</button>
          </div>
        )}
        <div style={{ height: total, position: "relative" }}>
          {indexes.map((index) => {
            const flow = rows[index];
            return (
              flow && (
                <Row
                  key={flow.id}
                  flow={flow}
                  top={index * ROW_HEIGHT}
                  selected={flow.id === selected}
                  onSelect={onPick ?? onSelect}
                />
              )
            );
          })}
        </div>
      </div>
      <footer className="count">
        {rows.length === view.total
          ? `${view.total} requests`
          : `${rows.length} of ${view.total} requests`}
      </footer>
    </div>
  );
}

interface RowProps {
  flow: Summary;
  top: number;
  selected: boolean;
  onSelect(id: number): void;
}

const Row = memo(function Row({ flow, top, selected, onSelect }: RowProps) {
  const active = flow.duration === null;
  const classes = ["row", isFailed(flow) && "failed", isOpaque(flow) && "tunnel"];
  return (
    <div
      role="row"
      aria-selected={selected}
      className={classes.filter(Boolean).join(" ")}
      style={{ transform: `translateY(${top}px)` }}
      onMouseDown={(event) => event.button === 0 && onSelect(flow.id)}
    >
      <div>{time(flow.started)}</div>
      <div>
        <StatusLabel flow={flow} />
      </div>
      <div>{flow.method}</div>
      <div title={flow.host}>{flow.host}</div>
      <div title={flow.operation ? `${flow.operation}\n${flow.url}` : flow.url}>
        {flow.operation && <b>{flow.operation} </b>}
        {pathOf(flow) || flow.error || OPAQUE[flow.kind]}
      </div>
      <div>{appOf(flow)}</div>
      <div>{flow.kind === "webSocket" ? "websocket" : shortType(flow.mime)}</div>
      <div className="end">{flow.responseSize > 0 ? size(flow.responseSize) : ""}</div>
      <div className="end">{active ? <Pulse /> : duration(flow.duration ?? 0)}</div>
    </div>
  );
});

export function StatusLabel({ flow }: { flow: Summary }) {
  if (flow.paused) return <b className="status paused">Paused</b>;
  if (flow.status !== null && flow.problem !== null) {
    return (
      <b className="status s5" title={flow.problem}>
        {flow.status} !
      </b>
    );
  }
  if (flow.status !== null) {
    return <b className={`status s${Math.floor(flow.status / 100)}`}>{flow.status}</b>;
  }
  if (flow.error !== null) return <b className="status s5">Error</b>;
  if (flow.kind === "tunnel") return <b className="status">Tunnel</b>;
  if (flow.kind === "unused") return <b className="status">Unused</b>;
  return <b className="status">…</b>;
}

const Pulse = () => <span className="pulse" role="img" aria-label="in progress" />;

const OPAQUE: Partial<Record<Summary["kind"], string>> = {
  tunnel: "not decrypted",
  unused: "closed without a request",
};

const isOpaque = (flow: Summary) => flow.kind in OPAQUE;

const shortType = (mime: string | null) =>
  mime?.replace(/^(application|text)\//, "").replace(/^(vnd\.|x-)/, "") ?? "";
