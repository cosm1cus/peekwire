import { MergeView } from "@codemirror/merge";
import { useEffect, useMemo, useRef, useState } from "react";
import type { Backend, BodyInfo, FlowDetail } from "./api";
import { viewer } from "./BodyView";
import { differs, type Pair, requestPairs, responsePairs } from "./compare";
import { duration, isText, prettyJson, size, time } from "./format";
import { StatusLabel } from "./Table";

/** Of each body. Comparing longer ones would take too long. */
const MAX_BODY = 2_000_000;

interface Props {
  backend: Backend;
  /** The ids of both, older first. */
  ids: [number, number];
  onClose(): void;
}

export function CompareDialog({ backend, ids, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [first, second] = ids;
  const [flows, setFlows] = useState<(FlowDetail | null)[] | null>(null);
  const [isRequest, setIsRequest] = useState(false);
  const [showSame, setShowSame] = useState(false);

  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    void Promise.all([backend.flow(first), backend.flow(second)]).then(setFlows);
  }, [backend, first, second]);

  const [a, b] = flows ?? [];
  const pairs = useMemo(
    () => (a && b ? { request: requestPairs(a, b), response: responsePairs(a, b) } : null),
    [a, b],
  );
  const shown = pairs && (isRequest ? pairs.request : pairs.response);
  const count = (pairs: Pair[]) => pairs.filter(differs).length;

  return (
    <dialog ref={dialog} className="compare" onClose={onClose} aria-label="Compare two requests">
      <div className="title">
        <h1>Compare</h1>
        <button onClick={onClose}>Close</button>
      </div>
      {flows && !(a && b) && <p>One of these requests was removed to free memory.</p>}
      {a && b && pairs && shown && (
        <>
          <div className="heads">
            <Head flow={a} />
            <Head flow={b} />
          </div>
          <div className="tabs" role="tablist" aria-label="Part">
            {([true, false] as const).map((request) => (
              <button
                key={String(request)}
                role="tab"
                aria-selected={request === isRequest}
                onClick={() => setIsRequest(request)}
              >
                {request ? "Request" : "Response"} {count(request ? pairs.request : pairs.response) || ""}
              </button>
            ))}
            <span className="spacer" />
            <label className="check">
              <input
                type="checkbox"
                checked={showSame}
                onChange={(event) => setShowSame(event.target.checked)}
              />
              Show what is the same
            </label>
          </div>
          <Rows pairs={showSame ? shown : shown.filter(differs)} />
          <Bodies
            key={String(isRequest)}
            backend={backend}
            flows={[a, b]}
            request={isRequest}
            showSame={showSame}
          />
        </>
      )}
    </dialog>
  );
}

function Head({ flow }: { flow: FlowDetail }) {
  return (
    <div>
      <StatusLabel flow={flow} /> <b>{flow.method}</b> <code title={flow.url}>{flow.url}</code>
      <small>
        {time(flow.started)}
        {flow.duration !== null && `  ·  ${duration(flow.duration)}`}
      </small>
    </div>
  );
}

function Rows({ pairs }: { pairs: Pair[] }) {
  if (pairs.length === 0) return <p className="same">The headers are the same.</p>;
  return (
    <div className="pairs">
      <table>
        <tbody>
          {pairs.map((pair, index) => (
            <tr key={index} className={differs(pair) ? "differs" : undefined}>
              <th scope="row">{pair.name}</th>
              <td>{pair.first ?? <i>none</i>}</td>
              <td>{pair.second ?? <i>none</i>}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** A body, as text if it is one. `cut` if this is only its beginning. */
type Read = { cut: boolean } & ({ text: string; isJson: boolean } | { data: Uint8Array });

async function read(backend: Backend, flow: FlowDetail, request: boolean): Promise<Read> {
  const special = await backend.view(flow.id, request, null).catch(() => null);
  if (special?.kind === "messages" && special.messages.length > 0) {
    const text = special.messages.map(({ text }) => prettyJson(text) ?? text).join("\n\n");
    return { text, isJson: true, cut: special.cut };
  }
  const { data, note } = await backend.body(flow.id, request, MAX_BODY);
  // Unpacked, a body can be much longer than what was kept of it.
  const cut = note === "cut";
  if (!isText(data)) return { data, cut };
  const text = new TextDecoder().decode(data);
  const pretty = /^\s*[[{]/.test(text) ? prettyJson(text) : null;
  return { text: pretty ?? text, isJson: pretty !== null, cut };
}

interface BodiesProps {
  backend: Backend;
  flows: [FlowDetail, FlowDetail];
  request: boolean;
  showSame: boolean;
}

function Bodies({ backend, flows, request, showSame }: BodiesProps) {
  const [a, b] = flows;
  const [bodies, setBodies] = useState<[Read, Read] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    Promise.all([read(backend, a, request), read(backend, b, request)])
      .then((found) => current && setBodies(found))
      .catch((error) => current && setError(String(error)));
    return () => {
      current = false;
    };
  }, [backend, a, b, request]);

  if (error) return <p className="same">{error}</p>;
  if (!bodies) return null;
  const infos = [a, b].map((flow) => (request ? flow.requestBody : flow.responseBody));
  const isPart = infos.some(isCut) || bodies.some(({ cut }) => cut);
  const note = isPart && "Only the beginning of long bodies is compared.";
  const [first, second] = bodies;
  if ("text" in first && "text" in second) {
    if (first.text === second.text) {
      return (
        <p className="same">{first.text === "" ? "Neither has a body." : "The bodies are the same."} {note}</p>
      );
    }
    return (
      <>
        {note && <p className="same">{note}</p>}
        <Merge
          texts={[first.text, second.text]}
          mime={first.isJson && second.isJson ? "application/json" : ""}
          showSame={showSame}
        />
      </>
    );
  }
  const isSame =
    "data" in first && "data" in second && first.data.length === second.data.length &&
    first.data.every((byte, index) => byte === second.data[index]);
  return (
    <p className="same">
      {isSame
        ? "The bodies are the same."
        : `The bodies differ, and are not text: ${infos.map((info) => size(info.size)).join(" and ")}.`}{" "}
      {note}
    </p>
  );
}

const isCut = (info: BodyInfo) => info.partial || info.evicted;

interface MergeProps {
  texts: [string, string];
  mime: string;
  showSame: boolean;
}

function Merge({ texts: [first, second], mime, showSame }: MergeProps) {
  const parent = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!parent.current) return;
    const view = new MergeView({
      parent: parent.current,
      a: { doc: first, extensions: viewer(first, mime, "First body") },
      b: { doc: second, extensions: viewer(second, mime, "Second body") },
      collapseUnchanged: showSame ? undefined : { margin: 3, minSize: 6 },
      // Beyond this, whole blocks are marked instead of single words.
      diffConfig: { scanLimit: 2000, timeout: 1000 },
    });
    return () => view.destroy();
  }, [first, second, mime, showSame]);
  return <div className="code merge" ref={parent} />;
}
