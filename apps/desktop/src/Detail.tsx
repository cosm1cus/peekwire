import { type ReactNode, useEffect, useState } from "react";
import type { Backend, FlowDetail, PhaseName, RejectedHost, RuleKind, Summary } from "./api";
import { BodyView } from "./BodyView";
import { duration, size } from "./format";
import { Menu } from "./Menu";
import { Messages } from "./Messages";
import { KINDS } from "./rules";
import { StatusLabel } from "./Table";

interface Props {
  height: number;
  backend: Backend;
  flow: Summary;
  bypassed: boolean;
  onBypass(): void;
  onDecryptAgain(rejected: RejectedHost): void;
  /** Failures become a notice. */
  onRun(work: () => Promise<void>): void;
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
  const { height, backend, flow, onRun } = props;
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

  const [copied, setCopied] = useState(false);
  const copy = (work: () => Promise<void>) =>
    onRun(async () => {
      await work();
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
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
        <Menu
          label={copied ? "Copied" : "Copy"}
          items={[
            ["URL", () => copy(() => navigator.clipboard.writeText(flow.url))],
            isHttp && ["cURL command", () => copy(() => backend.copyCurl(flow.id, false))],
            isHttp && [
              "cURL command for PowerShell",
              () => copy(() => backend.copyCurl(flow.id, true)),
            ],
          ]}
        />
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
        />
      ) : null}
    </section>
  );
}

type ExplanationProps = Pick<Props, "bypassed" | "onBypass" | "onDecryptAgain"> & {
  detail: FlowDetail;
};

function Content({ backend, ...props }: ExplanationProps & Pick<Props, "backend">) {
  const { detail } = props;
  const hasExchange = detail.kind === "http" || detail.kind === "webSocket";
  return (
    <>
      <Facts detail={detail} />
      <ByRules detail={detail} />
      <Explanation {...props} />
      {hasExchange && (
        <div className="sides">
          <Side title="Request" request backend={backend} detail={detail} />
          <Side title="Response" request={false} backend={backend} detail={detail} />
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
function Explanation({ detail, bypassed, onBypass, onDecryptAgain }: ExplanationProps) {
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

interface SideProps {
  title: string;
  request: boolean;
  backend: Backend;
  detail: FlowDetail;
}

/** The tab stays the same while moving through the list. */
const lastTab: Record<string, string> = {};

function Side({ title, request, backend, detail }: SideProps) {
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
      </div>
      {active === "headers" && <Pairs pairs={headers} />}
      {active === "query" && <Pairs pairs={query} />}
      {active === "trailers" && <Pairs pairs={trailers} />}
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
        />
      )}
    </div>
  );
}

function Pairs({ pairs }: { pairs: [string, string][] }) {
  if (pairs.length === 0) return <p className="empty">Nothing yet.</p>;
  return (
    <div className="pairs">
      <table>
        <tbody>
          {pairs.map(([name, value], index) => (
            // Names repeat, and the list never changes its order.
            <tr key={index}>
              <th scope="row">{name}</th>
              <td>{value}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const contentType = (headers: [string, string][]) =>
  headers.find(([name]) => name.toLowerCase() === "content-type")?.[1].toLowerCase() ?? "";

function queryOf(url: string): [string, string][] {
  const start = url.indexOf("?");
  return start < 0 ? [] : [...new URLSearchParams(url.slice(start))];
}
