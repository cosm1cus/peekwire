import { type KeyboardEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import type { Backend, FlowDetail, PhaseName, RejectedHost, RuleKind, Summary } from "./api";
import { BodyView } from "./BodyView";
import { duration, formatHeaders, size } from "./format";
import { isMod, letterOf, shortcut } from "./keys";
import { type Entry, Menu } from "./Menu";
import { Messages } from "./Messages";
import { KINDS } from "./rules";
import { StatusLabel } from "./Table";
import { useUi } from "./Ui";

interface Props {
  height: number;
  backend: Backend;
  flow: Summary;
  bypassed: boolean;
  onBypass(): void;
  onDecryptAgain(rejected: RejectedHost): void;
  /** No longer look into one app only. */
  onDecryptAll(): void;
  copyItems: Entry[];
  /** `what` completes "Copied …". */
  onCopyText(text: string, what: string): void;
  /** The whole body as text. */
  onCopyBody(request: boolean): void;
  onRepeat(): void;
  onEdit(): void;
  /** With the last one that went to the same place, if there is one. */
  onComparePrevious: (() => void) | undefined;
  onCompare(): void;
  /** Begin a rule about this request. */
  onRule(detail: FlowDetail, kind: RuleKind): void;
  /** Look at it while it waits at a breakpoint. */
  onReview(): void;
  onClose(): void;
}

export function Detail(props: Props) {
  const { height, backend, flow } = props;
  const [detail, setDetail] = useState<FlowDetail | null>(null);
  const [gone, setGone] = useState(false);

  // `flow` is a new object whenever something about it changed.
  useEffect(() => {
    let current = true;
    void backend.flow(flow.id).then((found) => {
      if (!current) return;
      if (found) setDetail(found);
      else setGone(true);
    });
    return () => {
      current = false;
    };
  }, [backend, flow]);

  const isHttp = flow.kind === "http";
  const canHaveRules = isHttp || flow.kind === "webSocket";

  return (
    <section className="detail" style={{ height }} aria-label="Details">
      <div className="detail-head">
        <StatusLabel flow={flow} />
        <b>{flow.method}</b>
        <code title={flow.url}>{flow.url}</code>
        {isHttp && (
          <>
            <button onClick={props.onRepeat} title="Send the same request again">
              Repeat
            </button>
            <button onClick={props.onEdit} title="Change the request and send it">
              Edit
            </button>
            <Menu
              label="Compare"
              items={[
                props.onComparePrevious && ["With the previous one like it", props.onComparePrevious],
                ["With another…", props.onCompare],
              ]}
            />
          </>
        )}
        {flow.paused && (
          <button className="primary" onClick={props.onReview}>
            Review
          </button>
        )}
        {canHaveRules && detail && (
          <Menu
            label="Rule"
            items={KINDS.map(([kind, name]) => [name, () => props.onRule(detail, kind)])}
          />
        )}
        <Menu label="Copy" items={props.copyItems} />
        <button onClick={props.onClose} aria-label="Close the details">
          ✕
        </button>
      </div>
      {gone ? (
        <p className="empty">This request was removed to free memory.</p>
      ) : detail ? (
        <Content
          backend={backend}
          detail={detail}
          bypassed={props.bypassed}
          onBypass={props.onBypass}
          onDecryptAgain={props.onDecryptAgain}
          onDecryptAll={props.onDecryptAll}
          onCopyText={props.onCopyText}
          onCopyBody={props.onCopyBody}
        />
      ) : null}
    </section>
  );
}

type ExplanationProps = Pick<Props, "bypassed" | "onBypass" | "onDecryptAgain" | "onDecryptAll"> & {
  detail: FlowDetail;
};

type Copying = Pick<Props, "backend" | "onCopyText" | "onCopyBody">;

function Content({ backend, onCopyText, onCopyBody, ...props }: ExplanationProps & Copying) {
  const { detail } = props;
  const sides = { backend, detail, onCopyText, onCopyBody };
  const hasExchange = detail.kind === "http" || detail.kind === "webSocket";
  return (
    <>
      <Facts detail={detail} />
      <ByRules detail={detail} />
      <Explanation {...props} />
      {hasExchange && (
        <div className="sides">
          <Side title="Request" request {...sides} />
          <Side title="Response" request={false} {...sides} />
        </div>
      )}
    </>
  );
}

const PHASES: [PhaseName, string][] = [
  ["dns", "DNS"],
  ["connect", "Connect"],
  ["tls", "TLS"],
  ["send", "Send"],
  ["wait", "Wait"],
  ["receive", "Receive"],
];

function Facts({ detail }: { detail: FlowDetail }) {
  const { server } = detail;
  const phases = PHASES.flatMap(([key, name]) => {
    const ms = detail.phases[key];
    return ms === null ? [] : [{ key, name, ms }];
  });
  const total = phases.reduce((sum, phase) => sum + phase.ms, 0);
  return (
    <div className="facts">
      {total > 0 && (
        <div className="timing">
          <div className="bar" aria-hidden="true">
            {phases.map(({ key, ms }) => (
              <i key={key} className={key} style={{ flexGrow: ms / total }} />
            ))}
          </div>
          <ul>
            {phases.map(({ key, name, ms }) => (
              <li key={key}>
                <i className={key} aria-hidden="true" />
                {name} <b>{duration(ms)}</b>
              </li>
            ))}
          </ul>
        </div>
      )}
      <p>
        {[
          detail.app && (detail.pid ? `${detail.app} (${detail.pid})` : detail.app),
          server?.address,
          server?.tlsVersion && `${server.tlsVersion} ${server.cipher}`,
          server?.reused && "connection reused",
          server?.proxy && `through ${server.proxy}`,
          server?.clientCertificate && "client certificate sent",
        ]
          .filter(Boolean)
          .join("  ·  ")}
      </p>
    </div>
  );
}

/** What rules did here, and what they have to tell. */
function ByRules({ detail }: { detail: FlowDetail }) {
  const { asked, rules, notes } = detail;
  if (rules.length === 0 && notes.length === 0) return null;
  return (
    <div className="by-rules">
      {rules.length > 0 && (
        <p>
          <b>Rules</b> {rules.join("  ·  ")}
        </p>
      )}
      {asked && (
        <p>
          <b>Asked for</b> <code>{asked.join(" ")}</code>
        </p>
      )}
      {notes.length > 0 && <pre>{notes.join("\n")}</pre>}
    </div>
  );
}

/** What failed, in words, and what can be done about it. */
function Explanation(props: ExplanationProps) {
  const { detail, bypassed, onBypass, onDecryptAgain, onDecryptAll } = props;
  const host = <code>{detail.host}</code>;
  const never = bypassed ? (
    <p>{host} is no longer decrypted. Try again in the app.</p>
  ) : (
    <button onClick={onBypass}>Stop decrypting {detail.host}</button>
  );
  let text: ReactNode;
  switch (detail.kind) {
    case "clientTlsFailed":
      text = (
        <>
          <p>
            {detail.app ?? "The app"} did not accept PeekWire’s certificate for {host}. Either the
            certificate is not trusted, or the app accepts only its own.
          </p>
          {never}
        </>
      );
      break;
    case "serverTlsFailed":
      text = (
        <>
          <p>
            PeekWire could not make a secure connection to {host}, so nothing was sent. Often its
            certificate is expired or made for another name.
          </p>
          {never}
        </>
      );
      break;
    case "connectFailed":
      text = <p>The server {host} could not be reached.</p>;
      break;
    case "unused":
      text = (
        <>
          <p>
            {detail.app ?? "The app"} connected to {host} and left without asking for anything.
            Browsers do this with spare connections. If the app reports an error, it does not accept
            PeekWire’s certificate.
          </p>
          {never}
        </>
      );
      break;
    case "tunnel":
      text = (
        <>
          <p>
            Passed on without being decrypted: {size(detail.requestSize)} sent,{" "}
            {size(detail.responseSize)} received.
          </p>
          {detail.tunnel === "rejected" && (
            <>
              <p>
                {detail.app ?? "The app"} refused PeekWire’s certificate for {host} several times.
                So that it keeps working, its connections to this host are left alone.
              </p>
              <button onClick={() => onDecryptAgain({ host: detail.host, app: detail.app })}>
                Decrypt again
              </button>
            </>
          )}
          {detail.tunnel === "bypassed" && (
            <p>{host} is on your list of hosts that are not decrypted.</p>
          )}
          {detail.tunnel === "otherApp" && (
            <>
              <p>You chose to look at one app only, and this request came from another one.</p>
              <button onClick={onDecryptAll}>Decrypt all apps</button>
            </>
          )}
          {detail.tunnel === "notHttp" && <p>The content is not HTTP.</p>}
          {detail.tunnel === "networkCheck" && (
            <p>
              Android checks here whether the Wi-Fi leads to the internet, and accepts only the
              original certificate. Otherwise it would use mobile data.
            </p>
          )}
        </>
      );
      break;
    default:
      if (detail.server?.clientCertificate === false) {
        text = (
          <p>
            {host} asked for a client certificate, and PeekWire has none for it. The one of the app
            cannot pass through PeekWire. Add it under Settings, Connections.
          </p>
        );
      } else if (detail.error !== null) {
        text = <p>No response arrived.</p>;
      } else if (detail.problem !== null) {
        text = <p>The answer reports a failure.</p>;
      } else {
        return null;
      }
  }
  return (
    <div className="explanation">
      {text}
      {(detail.error ?? detail.problem) && <pre>{detail.error ?? detail.problem}</pre>}
    </div>
  );
}

interface SideProps extends Copying {
  title: string;
  request: boolean;
  detail: FlowDetail;
}

/** The tab stays the same while moving through the list. */
const lastTab: Record<string, string> = {};

function Side({ title, request, backend, detail, onCopyText, onCopyBody }: SideProps) {
  const headers = request ? detail.requestHeaders : detail.responseHeaders;
  const body = request ? detail.requestBody : detail.responseBody;
  const trailers = request ? detail.requestTrailers : detail.responseTrailers;
  const version = request ? detail.requestVersion : detail.responseVersion;
  const query = request ? queryOf(detail.url) : [];
  const showMessages = !request && detail.kind === "webSocket";

  const tabs: [string, string][] = [["headers", `Headers ${headers.length}`]];
  if (query.length > 0) tabs.push(["query", `Query ${query.length}`]);
  if (showMessages) tabs.push(["messages", `Messages ${detail.messages}`]);
  else if (body.size > 0) tabs.push(["body", `Body ${size(body.size)}`]);

  if (trailers.length > 0) tabs.push(["trailers", `Trailers ${trailers.length}`]);

  const preferred = showMessages ? "messages" : request ? "headers" : "body";
  const [tab, setTab] = useState(lastTab[title] ?? preferred);
  const has = (tab: string) => tabs.some(([key]) => key === tab);
  const active = has(tab) ? tab : has("body") ? "body" : tabs.at(-1)![0];

  /** What the body looks like now, if that is text. */
  const shown = useRef<string | null>(null);
  const onText = useCallback((text: string | null) => {
    shown.current = text;
  }, []);
  const part = request ? "request" : "response";
  const canCopy = (active !== "headers" || headers.length > 0) && active !== "messages";
  const copy = () => {
    if (active === "headers") onCopyText(formatHeaders(headers), `the ${part} headers`);
    else if (active === "query") onCopyText(formatPairs(query), "the query");
    else if (active === "trailers") onCopyText(formatHeaders(trailers), "the trailers");
    else if (shown.current !== null) onCopyText(shown.current, `the ${part} body`);
    else onCopyBody(request);
  };
  const pairs = { onCopyText };

  return (
    <div className="side">
      <div className="tabs" role="tablist" aria-label={title}>
        <h2>{title}</h2>
        {tabs.map(([key, name]) => (
          <button
            key={key}
            role="tab"
            aria-selected={key === active}
            onClick={() => {
              lastTab[title] = key;
              setTab(key);
            }}
          >
            {name}
          </button>
        ))}
        <span className="spacer" />
        <small>{version}</small>
        {canCopy && (
          <button onClick={copy} title={`Copy the ${active} of the ${part}`}>
            Copy
          </button>
        )}
      </div>
      {active === "headers" && <Pairs pairs={headers} asText={formatHeaders} {...pairs} />}
      {active === "query" && <Pairs pairs={query} asText={formatPairs} {...pairs} />}
      {active === "trailers" && <Pairs pairs={trailers} asText={formatHeaders} {...pairs} />}
      {active === "messages" && <Messages backend={backend} detail={detail} />}
      {active === "body" && (
        <BodyView
          backend={backend}
          id={detail.id}
          url={detail.url}
          isGraphQl={detail.operation !== null}
          request={request}
          info={body}
          mime={contentType(headers)}
          onText={onText}
        />
      )}
    </div>
  );
}

interface PairsProps {
  pairs: [string, string][];
  asText(pairs: [string, string][]): string;
  onCopyText: Props["onCopyText"];
}

/** Names and values. The arrow keys move between them. */
function Pairs({ pairs, asText, onCopyText }: PairsProps) {
  const { menu } = useUi();
  const [lead, setLead] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  if (pairs.length === 0) return <p className="empty">Nothing yet.</p>;
  const at = Math.min(lead, pairs.length - 1);
  const copy = (index: number) => {
    const [name, value] = pairs[index]!;
    onCopyText(value, name);
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (isMod(event) && letterOf(event) === "c" && !getSelection()?.toString()) {
      copy(at);
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const next = Math.min(Math.max(at + (event.key === "ArrowDown" ? 1 : -1), 0), pairs.length - 1);
      setLead(next);
      root.current?.querySelectorAll("tr")[next]?.scrollIntoView({ block: "nearest" });
    } else return;
    event.preventDefault();
  };
  return (
    <div className="pairs" ref={root} tabIndex={0} onKeyDown={onKeyDown}>
      <table>
        <tbody>
          {pairs.map(([name, value], index) => (
            // Names repeat, and the list never changes its order.
            <tr
              key={index}
              className={index === at ? "lead" : undefined}
              onMouseDown={() => setLead(index)}
              onContextMenu={(event) => {
                // Selected text has the menu of the system.
                if (getSelection()?.toString()) return;
                setLead(index);
                menu(event, [
                  ["Copy value", () => copy(index), { keys: shortcut("C") }],
                  ["Copy name and value", () => onCopyText(asText([pairs[index]!]), name)],
                  ["Copy all", () => onCopyText(asText(pairs), `all ${pairs.length}`)],
                ]);
              }}
            >
              <th scope="row">{name}</th>
              <td>
                {value}
                <button tabIndex={-1} title={`Copy the value of ${name}`} onClick={() => copy(index)}>
                  Copy
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const formatPairs = (pairs: [string, string][]) =>
  pairs.map(([name, value]) => `${name}=${value}`).join("\n");

const contentType = (headers: [string, string][]) =>
  headers.find(([name]) => name.toLowerCase() === "content-type")?.[1].toLowerCase() ?? "";

function queryOf(url: string): [string, string][] {
  const start = url.indexOf("?");
  return start < 0 ? [] : [...new URLSearchParams(url.slice(start))];
}
