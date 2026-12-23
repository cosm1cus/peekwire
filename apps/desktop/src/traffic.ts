import type { Backend, Changes, Summary } from "./api";
import { appOf, compile, EMPTY_QUERY, type Query } from "./filter";

export type SortKey = "id" | "status" | "size" | "duration";
export interface Sort {
  key: SortKey;
  descending: boolean;
}

export interface Group {
  name: string;
  count: number;
}

/** What the window shows. A new object after every change. */
export interface View {
  rows: Summary[];
  total: number;
  apps: Group[];
  /** Of the chosen app and file. */
  hosts: Group[];
  /** Opened files. */
  sources: Group[];
  query: Query;
  sort: Sort;
}

const SORT_VALUE: Record<SortKey, (flow: Summary) => number> = {
  id: (f) => f.id,
  status: (f) => f.status ?? 0,
  size: (f) => f.responseSize,
  duration: (f) => f.duration ?? 0,
};

/** The recorded flows and the part of them that is listed. */
export class Traffic {
  private flows: Summary[] = [];
  private positions = new Map<number, number>();
  private revision = 0;
  private generation = -1;
  private listeners = new Set<() => void>();
  private refreshTimer: ReturnType<typeof setTimeout> | undefined;
  private lastCost = 0;
  private revealed: number | null = null;
  private view: View = {
    rows: [],
    total: 0,
    apps: [],
    hosts: [],
    sources: [],
    query: EMPTY_QUERY,
    sort: { key: "id", descending: false },
  };

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getView = () => this.view;

  get(id: number): Summary | undefined {
    const position = this.positions.get(id);
    return position === undefined ? undefined : this.flows[position];
  }

  /** Everything that is recorded, whatever the filter says. */
  all(): readonly Summary[] {
    return this.flows;
  }

  setQuery(query: Query) {
    const { app, source } = this.view.query;
    const { host } = query;
    if (host !== null && (query.app !== app || query.source !== source)) {
      const isThere = compile({ ...EMPTY_QUERY, app: query.app, source: query.source, host });
      if (!this.flows.some(isThere)) query = { ...query, host: null };
    }
    this.view = { ...this.view, query };
    this.refresh();
  }

  /** Drop the filter if it hides this flow, which may still be on its way. */
  reveal(id: number) {
    this.revealed = id;
    this.refresh();
  }

  setSort(sort: Sort) {
    this.view = { ...this.view, sort };
    this.refresh();
  }

  /** Fetch changes until `signal` stops it. */
  async follow(backend: Backend, signal: AbortSignal) {
    while (!signal.aborted) {
      let more = false;
      try {
        const changes = await backend.changes(this.revision);
        if (signal.aborted) return;
        this.apply(changes);
        more = changes.more;
      } catch (error) {
        console.error("cannot read the traffic", error);
      }
      const pause = more ? 0 : document.hidden ? 1000 : 100;
      await new Promise((resolve) => setTimeout(resolve, pause));
    }
  }

  apply(changes: Changes) {
    let changed = changes.flows.length > 0;
    if (changes.generation !== this.generation) {
      changed ||= this.flows.length > 0;
      this.generation = changes.generation;
      this.flows = [];
      this.positions.clear();
    }
    this.revision = changes.revision;

    let sorted = true;
    for (const flow of changes.flows) {
      const position = this.positions.get(flow.id);
      if (position !== undefined) {
        this.flows[position] = flow;
      } else {
        sorted &&= flow.id > (this.flows.at(-1)?.id ?? 0);
        this.positions.set(flow.id, this.flows.length);
        this.flows.push(flow);
      }
    }
    // Changes come in the order they happened, so a slow old flow can be late.
    if (!sorted) this.flows.sort((a, b) => a.id - b.id);
    const removed = this.flows.findIndex((flow) => flow.id >= changes.oldest);
    const gone = removed < 0 ? this.flows.length : removed;
    if (gone > 0) {
      this.flows.splice(0, gone);
      changed = true;
    }
    if (!sorted || gone > 0) {
      this.positions = new Map(this.flows.map((flow, i) => [flow.id, i]));
    }
    if (changed) this.refreshSoon();
  }

  /** Spends at most a fifth of the time on refreshing, however long the list is. */
  private refreshSoon() {
    this.refreshTimer ??= setTimeout(() => this.refresh(), this.lastCost * 4);
  }

  private refresh() {
    clearTimeout(this.refreshTimer);
    this.refreshTimer = undefined;
    const start = performance.now();
    const revealed = this.revealed === null ? undefined : this.get(this.revealed);
    if (revealed) {
      this.revealed = null;
      if (!compile(this.view.query)(revealed)) this.view = { ...this.view, query: EMPTY_QUERY };
    }
    const { query, sort } = this.view;
    const matches = compile(query);
    const rows: Summary[] = [];
    const apps = new Map<string, number>();
    const hosts = new Map<string, number>();
    const sources = new Map<string, number>();
    // It stays in the list while the user waits for its first request.
    if (query.app !== null) apps.set(query.app, 0);
    for (const flow of this.flows) {
      const app = appOf(flow);
      apps.set(app, (apps.get(app) ?? 0) + 1);
      if (
        (query.app === null || app === query.app) &&
        (query.source === null || flow.source === query.source)
      ) {
        hosts.set(flow.host, (hosts.get(flow.host) ?? 0) + 1);
      }
      if (flow.source !== null) sources.set(flow.source, (sources.get(flow.source) ?? 0) + 1);
      if (matches(flow)) rows.push(flow);
    }
    const value = SORT_VALUE[sort.key];
    if (sort.key !== "id") rows.sort((a, b) => value(a) - value(b) || a.id - b.id);
    if (sort.descending) rows.reverse();
    this.view = {
      rows,
      total: this.flows.length,
      apps: groups(apps),
      hosts: groups(hosts),
      sources: groups(sources),
      query,
      sort,
    };
    this.lastCost = performance.now() - start;
    for (const listener of this.listeners) listener();
  }
}

/** By name, so that entries keep their place while counts change. */
function groups(counts: Map<string, number>): Group[] {
  return [...counts]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => (a.name < b.name ? -1 : 1));
}
