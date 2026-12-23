import type { Summary } from "./api";

export interface Selection {
  ids: ReadonlySet<number>;
  /** Moves with the arrow keys. */
  lead: number | null;
  /** Where a range begins. */
  anchor: number | null;
  /** Its details are shown. A right click only marks a row. */
  open: boolean;
}

export const NOTHING_SELECTED: Selection = { ids: new Set(), lead: null, anchor: null, open: false };

export const one = (id: number, open = true): Selection => ({
  ids: new Set([id]), lead: id, anchor: id, open,
});

export function toggle(selection: Selection, id: number): Selection {
  const ids = new Set(selection.ids);
  if (!ids.delete(id)) ids.add(id);
  if (ids.size === 0) return NOTHING_SELECTED;
  return { ids, lead: id, anchor: id, open: true };
}

/** Everything between the anchor and this row, in the order of the list. */
export function extend(selection: Selection, rows: Summary[], to: number): Selection {
  const anchor = selection.anchor ?? to;
  const [a, b] = [anchor, to].map((id) => rows.findIndex((row) => row.id === id));
  if (a === undefined || b === undefined || b < 0) return selection;
  if (a < 0) return one(to);
  const range = rows.slice(Math.min(a, b), Math.max(a, b) + 1);
  return { ids: new Set(range.map((row) => row.id)), lead: to, anchor, open: true };
}

export function all(selection: Selection, rows: Summary[]): Selection {
  if (rows.length === 0) return selection;
  const last = rows.at(-1)!.id;
  return {
    ids: new Set(rows.map((row) => row.id)),
    lead: selection.lead ?? last, anchor: selection.anchor ?? rows[0]!.id, open: true,
  };
}
