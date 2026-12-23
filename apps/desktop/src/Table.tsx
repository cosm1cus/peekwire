import {
  type KeyboardEvent, memo, type MouseEvent, type PointerEvent, type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState,
} from "react";
import type { Summary } from "./api";
import {
  cellText, clampWidth, type Column, type ColumnKey, COLUMNS, EMPTY_LAYOUT, fit, isShown, type Layout, loadLayout, measure,
  saveLayout, statusText, template,
} from "./columns";
import { isFailed, pathOf } from "./filter";
import { duration, time } from "./format";
import { isMac, isMod, letterOf } from "./keys";
import type { Entry, Point } from "./Menu";
import { all, extend, NOTHING_SELECTED, one, type Selection, toggle } from "./selection";
import type { Sort, View } from "./traffic";
import { useUi } from "./Ui";
import { useRows } from "./useRows";

const ROW_HEIGHT = 26;
const STEP = 10;

interface Props {
  view: View;
  selection: Selection;
  onSelect(selection: Selection): void;
  /** What a click or Enter does instead of selecting. */
  onPick: ((id: number) => void) | undefined;
  /** Copy the chosen rows, as URLs or as cURL commands. */
  onCopy(curl: boolean): void;
  /** Open the menu of the rows that are chosen by then. */
  onMenu(at: Point, selection: Selection): void;
  onSort(sort: Sort): void;
  /** Shown if there are no rows. */
  empty: ReactNode;
}

export function Table({ view, selection, onSelect, onPick, onCopy, onMenu, onSort, empty }: Props) {
  const { rows, sort } = view;
  const { say, menu } = useUi();
  const scroller = useRef<HTMLDivElement>(null);
  const head = useRef<HTMLDivElement>(null);
  /** New rows are followed while the end is in view, until one is chosen. */
  const atEnd = useRef(true);
  const { indexes, total, top, show } = useRows(scroller, rows.length, ROW_HEIGHT);

  const [layout, setLayout] = useState(loadLayout);
  const change = (next: Layout) => {
    setLayout(next);
    saveLayout(next);
  };
  /** The most room that any column asks for and gets. */
  const [step, setStep] = useState(Infinity);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => {
      const room = entry!.contentRect.width;
      const steps = COLUMNS.map((column) => column.room ?? 0).filter((step) => step <= room);
      setStep(Math.max(...steps));
    });
    observer.observe(scroller.current!);
    return () => observer.disconnect();
  }, []);

  /** Grows with the longest host, but never shrinks under the user's eyes. */
  const widestHost = useRef(0);
  const host = useMemo(() => {
    const names = view.hosts.map(({ name }) => name);
    return (widestHost.current = Math.max(widestHost.current, measure(names, true)));
  }, [view.hosts]);
  const columns = useMemo(
    () => COLUMNS.filter((column) => isShown(column, layout.shown, step)),
    [layout.shown, step],
  );
  const sizes = template(columns, layout, host);

  const setWidth = (key: ColumnKey, width: number) =>
    change({ ...layout, widths: { ...layout.widths, [key]: clampWidth(width) } });
  const columnMenu: Entry[] = [
    ...COLUMNS.map((column): Entry => {
      const checked = columns.includes(column);
      const flip = () =>
        change({ ...layout, shown: { ...layout.shown, [column.key]: !checked } });
      return [column.name, flip, { checked, disabled: column.key === "path" }];
    }),
    "line",
    [
      "Fit all columns",
      () =>
        change({
          ...layout,
          widths: { ...layout.widths, ...Object.fromEntries(columns.map((c) => [c.key, fit(c, rows)])) },
        }),
    ],
    ["Reset columns", () => change(EMPTY_LAYOUT)],
  ];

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
    unseen.current = selection.lead;
  }, [selection.lead]);
  useEffect(() => {
    if (unseen.current === null) return;
    const index = rows.findIndex((row) => row.id === unseen.current);
    if (index < 0) return;
    unseen.current = null;
    atEnd.current = false;
    requestAnimationFrame(() => show(index));
  }, [selection.lead, rows, show]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (isMod(event) && !event.altKey) {
      const key = letterOf(event);
      if (key === "a" && !event.shiftKey) {
        event.preventDefault();
        onSelect(all(selection, rows));
        return;
      }
      if (key === "c" && !getSelection()?.toString()) {
        event.preventDefault();
        if (selection.ids.size > 0) onCopy(event.shiftKey);
        else say("Choose a request first.");
        return;
      }
    }
    if (event.key === "Enter" && selection.lead !== null) {
      if (onPick) onPick(selection.lead);
      else onSelect({ ...selection, open: true });
      return;
    }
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
    const current = rows.findIndex((row) => row.id === selection.lead);
    const next = rows[Math.min(Math.max(current + step, 0), rows.length - 1)]!.id;
    onSelect(event.shiftKey ? extend(selection, rows, next) : one(next));
  };

  // The rows are drawn once, whatever is chosen later.
  const latest = useRef({ selection, rows, onPick, onSelect });
  latest.current = { selection, rows, onPick, onSelect };
  const [onDown] = useState(() => (id: number, event: MouseEvent) => {
    const { selection, rows, onPick, onSelect } = latest.current;
    // On a Mac, this is a right click.
    if (event.button !== 0 || (isMac && event.ctrlKey)) return;
    if (onPick) onPick(id);
    else if (event.shiftKey) onSelect(extend(selection, rows, id));
    else if (isMod(event)) onSelect(toggle(selection, id));
    else onSelect(one(id));
  });

  const openMenu = (event: MouseEvent) => {
    event.preventDefault();
    if (onPick) return;
    const row = (event.target as Element).closest<HTMLElement>("[data-id]");
    if (row) {
      const id = Number(row.dataset.id);
      const chosen = selection.ids.has(id) ? selection : one(id, selection.open);
      onSelect(chosen);
      onMenu({ x: event.clientX, y: event.clientY }, chosen);
      return;
    }
    // Opened with the keyboard.
    const lead = scroller.current?.querySelector(`[data-id="${selection.lead}"]`);
    if (!lead) return;
    const { left, bottom } = lead.getBoundingClientRect();
    onMenu({ x: left + 60, y: bottom }, selection);
  };

  const chosen = selection.ids.size;
  return (
    <div
      className="table"
      style={{ "--columns": sizes.columns, "--least": `${sizes.least}px` } as React.CSSProperties}
    >
      <div
        role="grid"
        aria-rowcount={rows.length + 1}
        aria-label="Requests"
        aria-multiselectable
        className="grid"
      >
        <div className="head" ref={head} onContextMenu={(event) => menu(event, columnMenu)}>
          <div className="row" role="row" aria-rowindex={1}>
            {columns.map((column) => (
              <Head
                key={column.key}
                column={column}
                sort={sort}
                onSort={onSort}
                onWidth={(width) => setWidth(column.key, width)}
                onFit={() => setWidth(column.key, fit(column, rows))}
              />
            ))}
          </div>
        </div>
        <div
          ref={scroller}
          className="scroller"
          role="rowgroup"
          tabIndex={0}
          aria-activedescendant={selection.lead === null ? undefined : `row-${selection.lead}`}
          onKeyDown={onKeyDown}
          onContextMenu={openMenu}
          onScroll={({ currentTarget: t }) => {
            atEnd.current = t.scrollHeight - t.scrollTop - t.clientHeight < ROW_HEIGHT;
            head.current!.scrollLeft = t.scrollLeft;
          }}
        >
          {rows.length === 0 && <div className="empty">{empty}</div>}
          <div className="rows" style={{ height: total }}>
            {indexes.map((index) => {
              const flow = rows[index];
              return (
                flow && (
                  <Row
                    key={flow.id}
                    flow={flow}
                    index={index}
                    top={top(index)}
                    columns={columns}
                    selected={selection.ids.has(flow.id)}
                    onDown={onDown}
                  />
                )
              );
            })}
          </div>
        </div>
      </div>
      <footer className="foot">
        <span className="count" role="status">
          {chosen > 1 && `${chosen} selected · `}
          {rows.length === view.total
            ? `${view.total} requests`
            : `${rows.length} of ${view.total} requests`}
        </span>
        {chosen > 1 && (
          <button onClick={() => onSelect(NOTHING_SELECTED)}>Clear the selection</button>
        )}
        <span className="spacer" />
        <button
          aria-haspopup="menu"
          title="Choose what the list shows. Drag the edge of a heading to make a column wider."
          onClick={({ currentTarget }) => {
            const { left, top } = currentTarget.getBoundingClientRect();
            menu({ x: left, y: top }, columnMenu);
          }}
        >
          Columns
        </button>
      </footer>
    </div>
  );
}

interface HeadProps {
  column: Column;
  sort: Sort;
  onSort(sort: Sort): void;
  onWidth(width: number): void;
  onFit(): void;
}

function Head({ column, sort, onSort, onWidth, onFit }: HeadProps) {
  const cell = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const { sort: key, name } = column;
  const active = key !== undefined && sort.key === key;
  const width = () => cell.current!.getBoundingClientRect().width;
  const stop = () => (drag.current = null);
  return (
    <div
      ref={cell}
      role="columnheader"
      className={column.end ? "end" : undefined}
      aria-sort={active ? (sort.descending ? "descending" : "ascending") : undefined}
    >
      {key ? (
        <button
          onClick={() => onSort({ key, descending: active ? !sort.descending : key !== "id" })}
        >
          {name}
          {active && <span aria-hidden="true">{sort.descending ? " ↓" : " ↑"}</span>}
        </button>
      ) : (
        <span>{name}</span>
      )}
      <i
        role="separator"
        aria-orientation="vertical"
        aria-label={`Resize ${name}`}
        title="Drag to resize. Double-click to fit the content."
        tabIndex={0}
        onPointerDown={(event: PointerEvent) => {
          if (event.button !== 0) return;
          event.preventDefault();
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = { x: event.clientX, width: width() };
        }}
        onPointerMove={(event) => {
          if (!drag.current) return;
          const moved = event.clientX - drag.current.x;
          if (moved !== 0) onWidth(drag.current.width + moved);
        }}
        onPointerUp={stop}
        onPointerCancel={stop}
        onDoubleClick={onFit}
        onKeyDown={(event) => {
          if (event.key === "ArrowLeft") onWidth(width() - STEP);
          else if (event.key === "ArrowRight") onWidth(width() + STEP);
          else if (event.key === "Enter") onFit();
          else return;
          event.preventDefault();
        }}
      />
    </div>
  );
}

interface RowProps {
  flow: Summary;
  index: number;
  top: number;
  columns: Column[];
  selected: boolean;
  onDown(id: number, event: MouseEvent): void;
}

const Row = memo(function Row({ flow, index, top, columns, selected, onDown }: RowProps) {
  const classes = ["row", isFailed(flow) && "failed", isOpaque(flow) && "tunnel"];
  return (
    <div
      role="row"
      id={`row-${flow.id}`}
      data-id={flow.id}
      aria-rowindex={index + 2}
      aria-selected={selected}
      className={classes.filter(Boolean).join(" ")}
      style={{ transform: `translateY(${top}px)` }}
      onMouseDown={(event) => onDown(flow.id, event)}
    >
      {columns.map(({ key, end }) => (
        <div
          key={key}
          role="gridcell"
          className={end ? `col-${key} end` : `col-${key}`}
          title={titleOf(flow, key)}
        >
          <Cell flow={flow} column={key} />
        </div>
      ))}
    </div>
  );
});

function titleOf(flow: Summary, key: ColumnKey): string | undefined {
  switch (key) {
    case "time":
      return time(flow.started);
    case "path":
      return flow.operation ? `${flow.operation}\n${flow.url}` : flow.url;
    case "host":
    case "app":
      return cellText(flow, key);
    case "type":
      return flow.mime ?? undefined;
    default:
      return undefined;
  }
}

function Cell({ flow, column }: { flow: Summary; column: ColumnKey }) {
  switch (column) {
    case "status":
      return <StatusLabel flow={flow} />;
    case "path":
      return (
        <>
          {flow.operation && <b>{flow.operation} </b>}
          {pathOf(flow) || flow.error || OPAQUE[flow.kind]}
        </>
      );
    case "duration":
      return flow.duration === null ? <Pulse /> : duration(flow.duration);
    default:
      return cellText(flow, column);
  }
}

export function StatusLabel({ flow }: { flow: Summary }) {
  let kind = "";
  if (flow.paused) kind = "paused";
  else if (flow.status !== null) kind = flow.problem === null ? `s${Math.floor(flow.status / 100)}` : "s5";
  else if (flow.error !== null) kind = "s5";
  return (
    <b className={`status ${kind}`} title={flow.paused ? undefined : (flow.problem ?? undefined)}>
      {statusText(flow)}
    </b>
  );
}

const Pulse = () => <span className="pulse" role="img" aria-label="in progress" />;

const OPAQUE: Partial<Record<Summary["kind"], string>> = {
  tunnel: "not decrypted",
  unused: "closed without a request",
};

const isOpaque = (flow: Summary) => flow.kind in OPAQUE;
