import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AiDialog } from "./AiDialog";
import type { Backend, Status, Trust } from "./api";
import { Composer } from "./Composer";
import { Detail } from "./Detail";
import { EMPTY_QUERY } from "./filter";
import { SaveDialog } from "./SaveDialog";
import { SettingsDialog } from "./SettingsDialog";
import { Setup } from "./Setup";
import { Sidebar } from "./Sidebar";
import { Table } from "./Table";
import { Toolbar } from "./Toolbar";
import { Traffic } from "./traffic";
import { useSplit } from "./useSplit";

/** What the user can do to the proxy and the computer. Failures become a notice. */
export interface Actions {
  run(work: () => Promise<void>): Promise<void>;
  busy: boolean;
}

type Open = "settings" | "ai" | "save" | { compose: number | null };

export function App({ backend }: { backend: Backend }) {
  const [traffic] = useState(() => new Traffic());
  const view = useSyncExternalStore(traffic.subscribe, traffic.getView);
  const [status, setStatus] = useState<Status | null>(null);
  const [trust, setTrust] = useState<Trust | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const [open, setOpen] = useState<Open | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const filterInput = useRef<HTMLInputElement>(null);
  const detail = useSplit("detail-height", 340, 140, "y");
  const sidebar = useSplit("sidebar-width", 220, 140, "x");

  const refreshStatus = useCallback(async () => {
    setStatus(await backend.status());
    setTrust(await backend.certificateTrust());
  }, [backend]);

  const run = useCallback(
    async (work: () => Promise<void>) => {
      setBusy(true);
      setNotice(null);
      try {
        await work();
      } catch (error) {
        setNotice(String(error));
      }
      await refreshStatus().catch((error) => setNotice(String(error)));
      setBusy(false);
    },
    [refreshStatus],
  );

  useEffect(() => {
    const stop = new AbortController();
    void traffic.follow(backend, stop.signal);
    return () => stop.abort();
  }, [backend, traffic]);

  // Other programs can change the system proxy and the certificates, too.
  useEffect(() => {
    const refresh = () => void refreshStatus().catch((error) => setNotice(String(error)));
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refreshStatus]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key === "f") {
        // The content viewer has a search of its own.
        if ((event.target as Element).closest?.(".cm-editor")) return;
        event.preventDefault();
        filterInput.current?.select();
      } else if (event.key === "Escape" && !event.defaultPrevented) {
        setSelected(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const actions: Actions = { run, busy };
  const flow = selected === null ? undefined : traffic.get(selected);

  const close = () => setOpen(null);
  /** Show a request that was just sent, whatever the filter says. */
  const show = (id: number) => {
    const { rows, query } = traffic.getView();
    const isHidden = rows.length > 0 && query !== EMPTY_QUERY;
    if (isHidden) traffic.setQuery(EMPTY_QUERY);
    setSelected(id);
  };

  const openFile = () =>
    run(async () => {
      const opened = await backend.openTraffic();
      if (!opened) return;
      if (opened.damaged) {
        setNotice(`The end of this file is missing. ${opened.count} requests could be read.`);
      } else if (opened.count === 0) {
        setNotice("There are no requests in this file.");
      }
      traffic.setQuery(EMPTY_QUERY);
    });

  const bypass = (host: string) =>
    run(() => backend.setBypass([...new Set([...(status?.bypass ?? []), host])]));

  return (
    <div className="app">
      <Toolbar
        backend={backend}
        actions={actions}
        status={status}
        trust={trust}
        query={view.query}
        onQuery={(query) => traffic.setQuery(query)}
        filterInput={filterInput}
        onSettings={() => setOpen("settings")}
        onOpen={() => void openFile()}
        onSave={() => setOpen("save")}
        onCompose={() => setOpen({ compose: null })}
        onAi={() => setOpen("ai")}
      />
      {(notice ?? status?.error) && (
        <div className="notice" role="alert">
          <span>{notice ?? `The proxy is not running: ${status?.error}`}</span>
          {notice ? (
            <button onClick={() => setNotice(null)}>Dismiss</button>
          ) : (
            <button onClick={() => setOpen("settings")}>Change port</button>
          )}
        </div>
      )}
      <div className="columns">
        <Sidebar
          width={sidebar.size}
          view={view}
          onQuery={(query) => traffic.setQuery(query)}
        />
        <div {...sidebar.handle} aria-label="Resize the sidebar" />
        <main className="main">
          {view.total === 0 ? (
            <Setup
              backend={backend}
              actions={actions}
              status={status}
              trust={trust}
            />
          ) : (
            <Table
              view={view}
              selected={selected}
              onSelect={setSelected}
              onSort={(sort) => traffic.setSort(sort)}
              onReset={() => traffic.setQuery(EMPTY_QUERY)}
            />
          )}
          {flow && (
            <>
              <div {...detail.handle} aria-label="Resize the details" />
              <Detail
                key={flow.id}
                height={detail.size}
                backend={backend}
                flow={flow}
                bypassed={status?.bypass.includes(flow.host) ?? false}
                onBypass={() => void bypass(flow.host)}
                onDecryptAgain={(rejected) => void run(() => backend.decryptAgain(rejected))}
                onRun={(work) => void run(work)}
                onRepeat={() => void run(async () => show(await backend.repeat(flow.id)))}
                onEdit={() => setOpen({ compose: flow.id })}
                onClose={() => setSelected(null)}
              />
            </>
          )}
        </main>
      </div>
      {open === "settings" && status && (
        <SettingsDialog
          backend={backend}
          actions={actions}
          status={status}
          trust={trust}
          onClose={close}
        />
      )}
      {open === "ai" && status && (
        <AiDialog
          backend={backend}
          actions={actions}
          status={status}
          hosts={view.hosts}
          onClose={close}
        />
      )}
      {open === "save" && (
        <SaveDialog
          total={view.total}
          rows={view.rows}
          onSave={(saving) =>
            void run(async () => {
              await backend.saveTraffic(saving);
            })
          }
          onClose={close}
        />
      )}
      {typeof open === "object" && open !== null && (
        <Composer backend={backend} from={open.compose} onSent={show} onClose={close} />
      )}
    </div>
  );
}
