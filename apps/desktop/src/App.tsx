import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AiDialog } from "./AiDialog";
import type { Backend, FlowDetail, Rule, Rules, RuleKind, Status, Summary, Trust, Waiting } from "./api";
import { AndroidDialog } from "./AndroidDialog";
import { ApprovalDialog } from "./ApprovalDialog";
import { CaptureDialog } from "./CaptureDialog";
import { previousLike } from "./compare";
import { CompareDialog } from "./CompareDialog";
import { Composer } from "./Composer";
import { Detail } from "./Detail";
import { EMPTY_QUERY } from "./filter";
import type { Item } from "./Menu";
import { PausedDialog } from "./PausedDialog";
import { addressOf, likeResponse, newAction, newRule } from "./rules";
import { PhonesDialog } from "./PhonesDialog";
import { RulesDialog } from "./RulesDialog";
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

type Open =
  | { dialog: "settings" | "ai" | "save" | "phones" | "android" | "capture" }
  | { dialog: "compose"; from: number | null }
  | { dialog: "rules"; edit: Rule | null }
  | { dialog: "paused"; first: number }
  | { dialog: "compare"; ids: [number, number] };

const NOTHING: Waiting = { paused: [], approvals: [], strangers: [], rules: 0, capturing: false };
/** Longer answers are cut before they go into a rule. */
const MAX_LOCAL = 4 * 1024 * 1024;

export function App({ backend }: { backend: Backend }) {
  const [traffic] = useState(() => new Traffic());
  const view = useSyncExternalStore(traffic.subscribe, traffic.getView);
  const [status, setStatus] = useState<Status | null>(null);
  const [trust, setTrust] = useState<Trust | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const [open, setOpen] = useState<Open | null>(null);
  /** Waits for a second one to be compared with. */
  const [comparing, setComparing] = useState<Summary | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [rules, setRules] = useState<Rules | null>(null);
  const [waiting, setWaiting] = useState(NOTHING);
  /** Up to this one, the user wants to decide later. */
  const [putOff, setPutOff] = useState(0);
  /** Devices the user does not want to hear about. */
  const [ignored, setIgnored] = useState<string[]>([]);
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

  useEffect(() => {
    let stopped = false;
    let last = JSON.stringify(NOTHING);
    let newest = 0;
    const look = async () => {
      while (!stopped) {
        const found = await backend.waiting().catch(() => NOTHING);
        const text = JSON.stringify(found);
        if (text !== last && !stopped) {
          last = text;
          setWaiting(found);
          const id = found.approvals.at(-1)?.id ?? 0;
          if (id > newest && !document.hasFocus()) void backend.askAttention();
          newest = Math.max(newest, id);
        }
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
    };
    void look();
    return () => {
      stopped = true;
    };
  }, [backend]);

  useEffect(() => {
    void backend.rules().then(setRules);
  }, [backend, waiting.rules]);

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
        setComparing(null);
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
    traffic.reveal(id);
    setSelected(id);
  };

  const compare = (a: number, b: number) => {
    if (a === b) return;
    setComparing(null);
    setOpen({ dialog: "compare", ids: a < b ? [a, b] : [b, a] });
  };
  const previous = flow && previousLike(flow, view.rows);

  const settings = () => setOpen({ dialog: "settings" });
  const editRule = (edit: Rule | null) => setOpen({ dialog: "rules", edit });

  /** Begin a rule about this request. */
  const ruleFor = (detail: FlowDetail, kind: RuleKind) =>
    run(async () => {
      const url = kind === "dns" ? detail.host : addressOf(detail);
      let action = newAction(kind);
      if (action.kind === "mapLocal" && detail.status !== null) {
        const body = await backend.body(detail.id, false, MAX_LOCAL);
        // What is not text has to come from a file.
        const text = body.data.includes(0) ? "" : new TextDecoder().decode(body.data);
        action = likeResponse(detail, text);
      }
      editRule(newRule(action, url));
    });

  const [approval] = waiting.approvals;
  const [firstPaused] = waiting.paused;
  const stranger = waiting.strangers.find(({ address }) => !ignored.includes(address));
  const capture = () => setOpen({ dialog: "capture" });
  const programs: Item[] = [
    ...(status?.browsers ?? []).map(({ id, name }): Item => [
      name,
      () => void run(() => backend.openBrowser(id)),
    ]),
    ["Terminal", () => void run(() => backend.openTerminal())],
    ...(status?.captureSupported ? [["Running programs…", capture] as Item] : []),
    ["Android emulator…", () => setOpen({ dialog: "android" })],
    ...(status?.shells ?? []).map((shell): Item => [
      `Copy a line for ${shell === "powerShell" ? "PowerShell" : "bash or zsh"}`,
      () =>
        void run(async () => {
          await backend.copyTerminalLine(shell);
          setNotice("Copied. Paste it into the terminal: what you start there goes through PeekWire.");
        }),
    ]),
  ];
  const phones = () => setOpen({ dialog: "phones" });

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
        rules={rules}
        onRules={() => editRule(null)}
        onSettings={settings}
        onOpen={() => void openFile()}
        onSave={() => setOpen({ dialog: "save" })}
        onCompose={() => setOpen({ dialog: "compose", from: null })}
        onPhones={phones}
        programs={programs}
        capturing={waiting.capturing}
        onCapture={capture}
        onAi={() => setOpen({ dialog: "ai" })}
      />
      {(notice ?? status?.error) && (
        <div className="notice" role="alert">
          <span>{notice ?? `The proxy is not running: ${status?.error}`}</span>
          {notice ? (
            <button onClick={() => setNotice(null)}>Dismiss</button>
          ) : (
            <button onClick={settings}>Change port</button>
          )}
        </div>
      )}
      {approval && (
        <div className="waiting" role="status">
          <span>
            <b>{approval.client}</b> asks for permission: {approval.title}
          </span>
          <button onClick={() => setPutOff(approval.id - 1)}>Decide</button>
        </div>
      )}
      {stranger && (
        <div className="waiting" role="status">
          <span>
            <b>{stranger.name ?? "A device"}</b> at {stranger.address} wants to use PeekWire as its
            proxy.
          </span>
          <button
            disabled={busy}
            onClick={() => void run(() => backend.allowDevice(stranger.address))}
          >
            Allow
          </button>
          <button onClick={() => setIgnored([...ignored, stranger.address])}>Ignore</button>
        </div>
      )}
      {comparing && (
        <div className="waiting" role="status">
          <span>
            Click the request to compare with {comparing.method} {comparing.url}
          </span>
          <button onClick={() => setComparing(null)}>Cancel</button>
        </div>
      )}
      {firstPaused && (
        <div className="waiting" role="status">
          <span>
            {waiting.paused.length === 1
              ? `1 message waits at a breakpoint: ${firstPaused.method} ${firstPaused.url}`
              : `${waiting.paused.length} messages wait at breakpoints`}
          </span>
          <button onClick={() => setOpen({ dialog: "paused", first: firstPaused.id })}>
            Review
          </button>
          <button onClick={() => void run(() => backend.resumeAll())}>Continue all</button>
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
              onPhones={phones}
              programs={programs}
            />
          ) : (
            <Table
              view={view}
              selected={selected}
              onSelect={setSelected}
              onPick={comparing ? (id) => compare(comparing.id, id) : undefined}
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
                onEdit={() => setOpen({ dialog: "compose", from: flow.id })}
                onComparePrevious={previous && (() => compare(previous.id, flow.id))}
                onCompare={() => setComparing(flow)}
                onRule={(detail, kind) => void ruleFor(detail, kind)}
                onReview={() => {
                  const paused = waiting.paused.find((p) => p.flow === flow.id);
                  if (paused) setOpen({ dialog: "paused", first: paused.id });
                }}
                onClose={() => setSelected(null)}
              />
            </>
          )}
        </main>
      </div>
      {open?.dialog === "settings" && status && (
        <SettingsDialog
          backend={backend}
          actions={actions}
          status={status}
          trust={trust}
          onClose={close}
        />
      )}
      {open?.dialog === "phones" && (
        <PhonesDialog backend={backend} actions={actions} onClose={close} />
      )}
      {open?.dialog === "capture" && (
        <CaptureDialog backend={backend} trust={trust} onClose={close} />
      )}
      {open?.dialog === "android" && (
        <AndroidDialog backend={backend} onClose={close} />
      )}
      {open?.dialog === "ai" && status && (
        <AiDialog
          backend={backend}
          actions={actions}
          status={status}
          hosts={view.hosts}
          onClose={close}
        />
      )}
      {open?.dialog === "save" && (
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
      {open?.dialog === "compose" && (
        <Composer backend={backend} from={open.from} onSent={show} onClose={close} />
      )}
      {open?.dialog === "rules" && rules && (
        <RulesDialog
          backend={backend}
          actions={actions}
          rules={rules}
          edit={open.edit}
          onClose={close}
        />
      )}
      {open?.dialog === "compare" && (
        <CompareDialog backend={backend} ids={open.ids} onClose={close} />
      )}
      {open?.dialog === "paused" && (
        <PausedDialog
          backend={backend}
          waiting={waiting.paused}
          first={open.first}
          onClose={close}
        />
      )}
      {/* Never on top of what the user is doing. */}
      {approval && approval.id > putOff && open === null && (
        <ApprovalDialog
          key={approval.id}
          backend={backend}
          approval={approval}
          onDecided={() => setPutOff(approval.id)}
          onClose={() => setPutOff((last) => Math.max(last, approval.id))}
        />
      )}
    </div>
  );
}
