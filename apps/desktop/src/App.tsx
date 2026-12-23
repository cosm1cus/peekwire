import { type MouseEvent, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { AiDialog } from "./AiDialog";
import type { Backend, CopyFormat, FlowDetail, Rule, Rules, RuleKind, Status, Summary, Trust, Waiting } from "./api";
import { AndroidDialog } from "./AndroidDialog";
import { AppDialog } from "./AppDialog";
import { ApprovalDialog } from "./ApprovalDialog";
import { CaptureDialog } from "./CaptureDialog";
import { ClearDialog } from "./ClearDialog";
import { asTable } from "./columns";
import { previousLike } from "./compare";
import { CompareDialog } from "./CompareDialog";
import { Composer } from "./Composer";
import { count, said } from "./copying";
import { type FromCurl, fromPaste } from "./curl";
import { Detail } from "./Detail";
import { appOf, describe, EMPTY_QUERY } from "./filter";
import { byApp } from "./hosts";
import { isMod, letterOf, shortcut } from "./keys";
import type { Entry, Item, Point } from "./Menu";
import { PausedDialog } from "./PausedDialog";
import { addressOf, answerText, KINDS, likeResponse, newAction, newRule } from "./rules";
import { PhonesDialog } from "./PhonesDialog";
import { RulesDialog } from "./RulesDialog";
import { SaveDialog } from "./SaveDialog";
import { Selected } from "./Selected";
import { NOTHING_SELECTED, one, type Selection } from "./selection";
import { SettingsDialog } from "./SettingsDialog";
import { Setup } from "./Setup";
import { Sidebar } from "./Sidebar";
import { Table } from "./Table";
import { Toolbar } from "./Toolbar";
import { Traffic } from "./traffic";
import { useUi } from "./Ui";
import { useSplit } from "./useSplit";

/** What the user can do to the proxy and the computer. Failures become a notice. */
export interface Actions {
  run(work: () => Promise<void>): Promise<void>;
  busy: boolean;
}

type Open =
  | { dialog: "settings" | "phones" | "android" | "capture" | "app" | "clear" }
  | { dialog: "ai"; add: string[] }
  | { dialog: "save"; ids: number[] }
  | { dialog: "compose"; from: number | null; pasted: FromCurl | null }
  | { dialog: "rules"; edit: Rule | null; note: string | null }
  | { dialog: "paused"; first: number }
  | { dialog: "compare"; ids: [number, number] };

const NOTHING: Waiting = { paused: [], approvals: [], strangers: [], rules: 0, capturing: false };
/** Longer answers are cut before they go into a rule. */
const MAX_LOCAL = 4 * 1024 * 1024;
/** Fewer are soon there again. */
const MANY = 100;
/** Has a clipboard of its own. */
const TEXTS = "input, textarea, select, .cm-editor";

export function App({ backend }: { backend: Backend }) {
  const { say, menu } = useUi();
  const [traffic] = useState(() => new Traffic());
  const view = useSyncExternalStore(traffic.subscribe, traffic.getView);
  const [status, setStatus] = useState<Status | null>(null);
  const [trust, setTrust] = useState<Trust | null>(null);
  const [selection, setSelection] = useState<Selection>(NOTHING_SELECTED);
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
      if ((event.ctrlKey || event.metaKey) && !event.shiftKey && letterOf(event) === "f") {
        // The content viewer has a search of its own.
        if ((event.target as Element).closest?.(".cm-editor")) return;
        event.preventDefault();
        filterInput.current?.select();
      } else if ((event.target as Element).closest?.("dialog") || event.defaultPrevented) {
        // It has keys of its own.
      } else if (isMod(event) && !event.shiftKey && letterOf(event) === "n") {
        event.preventDefault();
        setOpen((open) => open ?? { dialog: "compose", from: null, pasted: null });
      } else if (event.key === "Escape") {
        setSelection(NOTHING_SELECTED);
        setComparing(null);
      }
    };
    const onPaste = (event: ClipboardEvent) => {
      if ((event.target as Element).closest?.(`dialog, ${TEXTS}`)) return;
      const text = event.clipboardData?.getData("text/plain") ?? "";
      const pasted = fromPaste(text);
      if (pasted) setOpen((open) => open ?? { dialog: "compose", from: null, pasted });
      else if (text.trim()) say("Paste an address or a cURL command to make a request of it.");
    };
    // On a Mac, pasting needs this wherever nothing can be typed.
    const allow = (event: Event) => {
      if (!(event.target as Element).closest?.(TEXTS)) event.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("paste", onPaste);
    document.addEventListener("beforepaste", allow);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("paste", onPaste);
      document.removeEventListener("beforepaste", allow);
    };
  }, [say]);

  const actions: Actions = { run, busy };
  /** In the order of the list. One request stays chosen even if the filter hides it. */
  const chosen = useMemo(() => {
    const { ids } = selection;
    if (ids.size === 0) return [];
    if (ids.size > 1) return view.rows.filter((row) => ids.has(row.id));
    const flow = traffic.get([...ids][0]!);
    return flow ? [flow] : [];
  }, [selection, view, traffic]);
  // What the filter hides must not be copied by surprise.
  if (selection.ids.size > 1 && chosen.length < selection.ids.size) {
    const ids = new Set(chosen.map((flow) => flow.id));
    const keep = (id: number | null) => (id !== null && ids.has(id) ? id : (chosen[0]?.id ?? null));
    setSelection({
      ids,
      lead: keep(selection.lead),
      anchor: keep(selection.anchor),
      open: selection.open && ids.size > 0,
    });
  }
  const flow = selection.open && chosen.length === 1 ? chosen[0] : undefined;

  const close = () => setOpen(null);
  /** Show a request that was just sent, whatever the filter says. */
  const show = (id: number) => {
    traffic.reveal(id);
    setSelection(one(id));
  };

  const compare = (a: number, b: number) => {
    if (a === b) return;
    setComparing(null);
    setOpen({ dialog: "compare", ids: a < b ? [a, b] : [b, a] });
  };
  const previous = flow && previousLike(flow, view.rows);

  const settings = () => setOpen({ dialog: "settings" });
  const editRule = (edit: Rule | null, note: string | null = null) =>
    setOpen({ dialog: "rules", edit, note });
  const compose = (from: number | null) => setOpen({ dialog: "compose", from, pasted: null });
  const save = (flows: Summary[]) =>
    setOpen({ dialog: "save", ids: flows.map((flow) => flow.id) });
  const letAiSee = (hosts: string[]) => setOpen({ dialog: "ai", add: hosts });

  const fail = (error: unknown) => setNotice(String(error));
  const copyText = (text: string, what: string) =>
    backend.copyText(text).then(() => say(`Copied ${what}.`), fail);
  const copy = async (flows: Summary[], format: CopyFormat, hide = format === "har") => {
    try {
      const copied = await backend.copyFlows(flows.map((flow) => flow.id), format, hide);
      // Nobody expects a warning about an address.
      const hasSecrets = copied.hasSecrets && format !== "url";
      const other = hide ? "Copy with them" : "Copy without them";
      say(
        said(format, { ...copied, hasSecrets }, hide),
        hasSecrets ? [other, () => void copy(flows, format, !hide)] : undefined,
      );
    } catch (error) {
      if (String(error).startsWith("Too much")) say(String(error), ["Save…", () => save(flows)]);
      else fail(error);
    }
  };
  const copyUrls = (flows: Summary[]) => void copy(flows, "url");

  /** Every way to copy these requests. */
  const copyItems = (flows: Summary[]): Entry[] => {
    const [first] = flows;
    const single = flows.length === 1;
    const hasHttp = flows.some((flow) => flow.kind === "http");
    const hasExchange = hasHttp || flows.some((flow) => flow.kind === "webSocket");
    const item = (label: string, format: CopyFormat, keys?: string, disabled = false): Item => [
      label,
      () => void copy(flows, format),
      { ...(keys && { keys }), disabled },
    ];
    return [
      item(single ? "Copy URL" : `Copy ${flows.length} URLs`, "url", shortcut("C")),
      item("Copy as cURL", "curl", shortcut("C", true), !hasHttp),
      status?.shells.includes("powerShell") &&
        item("Copy as cURL for PowerShell", "curlPowerShell", undefined, !hasHttp),
      "line",
      item("Copy request headers", "requestHeaders", undefined, !hasExchange),
      item("Copy response headers", "responseHeaders", undefined, !hasExchange),
      single && item("Copy request body", "requestBody", undefined, first?.requestSize === 0),
      single && item("Copy response body", "responseBody", undefined, first?.responseSize === 0),
      "line",
      [
        "Copy as table",
        () => void copyText(asTable(flows), single ? "the row" : count(flows.length, "row")),
      ],
      item("Copy as HAR", "har", undefined, !hasExchange),
    ];
  };

  const only = (part: Partial<typeof EMPTY_QUERY>) => traffic.setQuery({ ...EMPTY_QUERY, ...part });
  const recordedHosts = (app: string) =>
    byApp(traffic.all().filter((flow) => appOf(flow) === app)).flatMap(({ hosts }) =>
      hosts.map(({ name }) => name),
    );
  const copyHosts = (hosts: string[]) => void copyText(hosts.join("\n"), count(hosts.length, "host"));
  const stopDecrypting = (host: string): Entry =>
    !status?.bypass.includes(host) && ["Stop decrypting this host", () => void bypass(host)];

  const appMenu = (event: MouseEvent, app: string) => {
    const flows = traffic.all().filter((flow) => appOf(flow) === app);
    const hosts = recordedHosts(app);
    menu(event, [
      ["Show only this app", () => only({ app })],
      "line",
      [`Copy its ${count(hosts.length, "host")}`, () => copyHosts(hosts)],
      [`Copy its ${count(flows.length, "URL")}`, () => copyUrls(flows)],
      "line",
      ["Let AI see its hosts…", () => letAiSee(hosts)],
      ["Save its requests…", () => save(flows)],
    ]);
  };
  const hostMenu = (event: MouseEvent, host: string) => {
    const flows = traffic.all().filter((flow) => flow.host === host);
    menu(event, [
      ["Show only this host", () => only({ host })],
      "line",
      ["Copy host", () => void copyText(host, "the host")],
      [`Copy its ${count(flows.length, "URL")}`, () => copyUrls(flows)],
      "line",
      ["Let AI see this host…", () => letAiSee([host])],
      stopDecrypting(host),
    ]);
  };
  const rowMenu = (at: Point, { ids }: Selection) => {
    const flows = view.rows.filter((row) => ids.has(row.id));
    const [first] = flows;
    if (!first) return;
    const hosts = [...new Set(flows.map((flow) => flow.host))];
    if (flows.length > 1) {
      menu(at, [
        ...copyItems(flows),
        "line",
        canCompare(flows) && ["Compare", () => compare(flows[0]!.id, flows[1]!.id)],
        [`Let AI see ${hosts.length === 1 ? "this host" : `these ${hosts.length} hosts`}…`, () => letAiSee(hosts)],
        ["Save…", () => save(flows)],
      ]);
      return;
    }
    const { id, host, kind } = first;
    const isHttp = kind === "http";
    const canHaveRules = isHttp || kind === "webSocket";
    const app = appOf(first);
    menu(at, [
      ...copyItems(flows).slice(0, 2),
      ["Copy response body", () => void copy(flows, "responseBody"), { disabled: first.responseSize === 0 }],
      ["Copy something else…", () => menu(at, copyItems(flows))],
      "line",
      isHttp && ["Repeat", () => void repeat(id)],
      isHttp && ["Edit and send…", () => compose(id)],
      isHttp && ["Compare with…", () => setComparing(first)],
      canHaveRules && [
        "New rule…",
        () =>
          menu(at, KINDS.map(([kind, name]): Item => [
            name,
            () =>
              void run(async () => {
                const detail = await backend.flow(id);
                if (detail) await ruleFor(detail, kind);
              }),
          ])),
      ],
      "line",
      ["Show only this app", () => only({ app })],
      ["Show only this host", () => only({ host })],
      [
        "Hide this host",
        () =>
          traffic.setQuery({ ...view.query, text: `${view.query.text} -host:=${host}`.trim() }),
      ],
      "line",
      ["Let AI see this host…", () => letAiSee([host])],
      stopDecrypting(host),
    ]);
  };
  const repeat = (id: number) => run(async () => show(await backend.repeat(id)));

  /** Begin a rule about this request. */
  const ruleFor = (detail: FlowDetail, kind: RuleKind) =>
    run(async () => {
      const url = kind === "dns" ? detail.host : addressOf(detail);
      let action = newAction(kind);
      let note = null;
      if (action.kind === "mapLocal" && detail.status !== null) {
        const body = await backend.body(detail.id, false, MAX_LOCAL);
        const answer = answerText(detail, body);
        action = likeResponse(detail, answer.text);
        note = answer.note;
      }
      editRule(newRule(action, url), note);
    });

  const [approval] = waiting.approvals;
  /** One that waits longer must not hide those that came after it. */
  const undecided = waiting.approvals.find(({ id }) => id > putOff);
  const [firstPaused] = waiting.paused;
  const stranger = waiting.strangers.find(({ address }) => !ignored.includes(address));
  const capture = () => setOpen({ dialog: "capture" });
  const chooseApp = () => setOpen({ dialog: "app" });
  const programs: Item[] = [
    ["One app…", chooseApp],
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
          say("Copied. Paste it into the terminal: what you start there goes through PeekWire.", [
            "OK",
            () => {},
          ]);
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

  const showAll = () =>
    run(async () => {
      if (status?.onlyApp != null) await backend.setOnlyApp(null);
      traffic.setQuery(EMPTY_QUERY);
    });
  const { app } = view.query;
  const onlyApp = status?.onlyApp ?? null;
  const isWaitingForApp = app !== null && !view.apps.some((one) => one.name === app && one.count > 0);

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
        onClear={() => {
          if (view.total > MANY) setOpen({ dialog: "clear" });
          else void run(() => backend.clear());
        }}
        onSave={() => save(chosen.length > 1 ? chosen : [])}
        onCompose={() => compose(null)}
        onPhones={phones}
        programs={programs}
        capturing={waiting.capturing}
        onCapture={capture}
        onAi={() => letAiSee([])}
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
            {waiting.approvals.length > 1 && ` · ${waiting.approvals.length - 1} more`}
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
          onAppMenu={appMenu}
          onHostMenu={hostMenu}
        />
        <div {...sidebar.handle} aria-label="Resize the sidebar" />
        <main className="main">
          {(app !== null || onlyApp !== null) && (
            <div className="only" role="status">
              <span>
                Only <b>{app ?? onlyApp}</b>
                {app !== null && ` · ${count(view.hosts.length, "host")}`}
                {onlyApp !== null &&
                  (app === null || app === onlyApp
                    ? " · other apps are not decrypted"
                    : ` · only ${onlyApp} is decrypted`)}
              </span>
              {app !== null && view.hosts.length > 0 && (
                <>
                  <button onClick={() => copyHosts(recordedHosts(app))}>Copy hosts</button>
                  <button onClick={() => letAiSee(recordedHosts(app))}>Let AI see them…</button>
                </>
              )}
              <button disabled={busy} onClick={() => void showAll()}>
                Show all apps
              </button>
            </div>
          )}
          {view.total === 0 ? (
            <Setup
              backend={backend}
              actions={actions}
              status={status}
              trust={trust}
              onPhones={phones}
              // The first of them is a button of its own there.
              programs={programs.slice(1)}
              app={app}
              onApp={chooseApp}
            />
          ) : (
            <Table
              view={view}
              selection={selection}
              onSelect={setSelection}
              onCopy={(curl) => void copy(chosen, curl ? "curl" : "url")}
              onMenu={rowMenu}
              onPick={comparing ? (id) => compare(comparing.id, id) : undefined}
              onSort={(sort) => traffic.setSort(sort)}
              empty={
                isWaitingForApp ? (
                  <>
                    <p>
                      Nothing from {app} yet. Quit it completely and open it again.
                      {status?.systemProxy === false && " The system proxy is off, too."}
                    </p>
                    <p>
                      {status?.captureSupported
                        ? "Some apps ignore the system proxy. Choose those under Start, Running programs."
                        : "Some apps ignore the system proxy. PeekWire cannot see those on this system yet."}
                    </p>
                    <button onClick={() => void showAll()}>Show all apps</button>
                  </>
                ) : (
                  <>
                    <p>{describe(view.query)}</p>
                    <button onClick={() => traffic.setQuery(EMPTY_QUERY)}>Show all</button>
                  </>
                )
              }
            />
          )}
          {selection.open && chosen.length > 1 && (
            <>
              <div {...detail.handle} aria-label="Resize the details" />
              <Selected
                height={detail.size}
                flows={chosen}
                copyItems={copyItems(chosen)}
                onSave={() => save(chosen)}
                onCompare={
                  canCompare(chosen) ? () => compare(chosen[0]!.id, chosen[1]!.id) : undefined
                }
                onClose={() => setSelection(NOTHING_SELECTED)}
              />
            </>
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
                onDecryptAll={() => void run(() => backend.setOnlyApp(null))}
                copyItems={copyItems([flow])}
                onCopyText={(text, what) => void copyText(text, what)}
                onCopyBody={(request) => void copy([flow], request ? "requestBody" : "responseBody")}
                onRepeat={() => void repeat(flow.id)}
                onEdit={() => compose(flow.id)}
                onComparePrevious={previous && (() => compare(previous.id, flow.id))}
                onCompare={() => setComparing(flow)}
                onRule={(detail, kind) => void ruleFor(detail, kind)}
                onReview={() => {
                  const paused = waiting.paused.find((p) => p.flow === flow.id);
                  if (paused) setOpen({ dialog: "paused", first: paused.id });
                }}
                onClose={() => setSelection(NOTHING_SELECTED)}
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
      {open?.dialog === "app" && status && (
        <AppDialog
          backend={backend}
          actions={actions}
          status={status}
          apps={view.apps}
          onChoose={(name, alone) => {
            close();
            void run(async () => {
              await backend.setOnlyApp(alone ? name : null);
              only({ app: name });
            });
          }}
          onCapture={status.captureSupported ? capture : undefined}
          onClose={close}
        />
      )}
      {open?.dialog === "clear" && (
        <ClearDialog
          total={view.total}
          onClear={() => void run(() => backend.clear())}
          onClose={close}
        />
      )}
      {open?.dialog === "android" && (
        <AndroidDialog backend={backend} onClose={close} />
      )}
      {open?.dialog === "ai" && status && (
        <AiDialog
          backend={backend}
          actions={actions}
          status={status}
          flows={traffic.all()}
          add={open.add}
          onClose={close}
        />
      )}
      {open?.dialog === "save" && (
        <SaveDialog
          total={view.total}
          rows={view.rows}
          selected={open.ids}
          onSave={(saving) =>
            void run(async () => {
              await backend.saveTraffic(saving);
            })
          }
          onClose={close}
        />
      )}
      {open?.dialog === "compose" && (
        <Composer
          backend={backend}
          from={open.from}
          pasted={open.pasted}
          onSent={show}
          onClose={close}
        />
      )}
      {open?.dialog === "rules" && rules && (
        <RulesDialog
          backend={backend}
          actions={actions}
          rules={rules}
          edit={open.edit}
          note={open.note}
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
      {undecided && open === null && (
        <ApprovalDialog
          key={undecided.id}
          backend={backend}
          approval={undecided}
          onDecided={() => setPutOff(undecided.id)}
          onClose={() => setPutOff((last) => Math.max(last, undecided.id))}
        />
      )}
    </div>
  );
}

const canCompare = (flows: Summary[]) =>
  flows.length === 2 && flows.every((flow) => flow.kind === "http");
