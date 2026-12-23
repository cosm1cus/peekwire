import { css } from "@codemirror/lang-css";
import { html } from "@codemirror/lang-html";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { xml } from "@codemirror/lang-xml";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { search, searchKeymap } from "@codemirror/search";
import { EditorState, type Extension } from "@codemirror/state";
import { EditorView, keymap, lineNumbers } from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { Backend, BodyContent, BodyInfo, Special } from "./api";
import { hexLine, isText, prettyJson, size } from "./format";
import { SPECIAL_NAMES, SpecialView } from "./SpecialView";
import { useRows } from "./useRows";

const FIRST_LOOK = 2_000_000;
const EVERYTHING = 64 * 1024 * 1024;

type Mode = "special" | "pretty" | "text" | "hex" | "image";

/** Worth asking the Rust side to take the body apart. */
const SPECIAL = /^(text\/event-stream|application\/.*(grpc|protobuf|protobuffer))/;

/** The types the user chose for messages without a schema, by address. */
const chosenTypes = new Map<string, string>();

interface Props {
  backend: Backend;
  id: number;
  url: string;
  isGraphQl: boolean;
  request: boolean;
  info: BodyInfo;
  mime: string;
  onText(text: string | null): void;
}

export function BodyView({ backend, id, url, isGraphQl, request, info, mime, onText }: Props) {
  const [limit, setLimit] = useState(FIRST_LOOK);
  const [content, setContent] = useState<BodyContent | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    backend
      .body(id, request, limit)
      .then((body) => current && setContent(body))
      .catch((e) => current && setError(String(e)));
    return () => {
      current = false;
    };
  }, [backend, id, request, limit, info.kept]);

  const place = `${request} ${url.split("?")[0]}`;
  const [type, setType] = useState(chosenTypes.get(place) ?? null);
  const [special, setSpecial] = useState<Special | null>(null);
  const isSpecial = SPECIAL.test(mime) || (request && isGraphQl);
  useEffect(() => {
    if (!isSpecial) return;
    let current = true;
    // Failing is no reason to show an error: the body itself is there.
    const look = backend.view(id, request, type).catch(() => null);
    void look.then((found) => current && setSpecial(found));
    return () => {
      current = false;
    };
  }, [backend, id, request, type, isSpecial, info.kept]);

  // Of a part, the whole is copied.
  const isCut = content?.note === "cut";
  useEffect(() => {
    if (isCut) onText(null);
  }, [isCut, onText]);

  if (error) return <p className="empty">{error}</p>;
  if (info.evicted) {
    return <p className="empty">This content ({size(info.size)}) was removed to free memory.</p>;
  }
  if (!content) return <div className="body" />;
  const notes = [
    info.partial && `Only the first ${size(info.kept)} were kept.`,
    info.state === "broken" && "The transfer broke off.",
    content.note === "damaged" && "The compressed content is damaged. This is what could be read.",
    content.note === "encoded" && "Shown as sent, because its encoding is unknown.",
  ].filter(Boolean);
  return (
    <div className="body">
      {notes.length > 0 && <p className="body-note">{notes.join(" ")}</p>}
      {isCut && (
        <p className="body-note">
          The first {size(limit)}.{" "}
          <button onClick={() => setLimit(EVERYTHING)}>Load all</button>
        </p>
      )}
      <ContentView
        data={content.data}
        mime={mime}
        onText={isCut ? undefined : onText}
        special={
          special && {
            name: SPECIAL_NAMES[special.kind],
            content: (
              <SpecialView
                backend={backend}
                special={special}
                chosen={type}
                onChoose={(type) => {
                  if (type === null) chosenTypes.delete(place);
                  else chosenTypes.set(place, type);
                  setType(type);
                }}
              />
            ),
          }
        }
      />
    </div>
  );
}

interface ContentProps {
  data: Uint8Array;
  mime: string;
  /** Another way to look at it, better than the others. */
  special?: { name: string; content: ReactNode } | null;
  /** Told which text is on the screen, or `null` if it is none. */
  onText?: ((text: string | null) => void) | undefined;
}

export function ContentView({ data, mime, special, onText }: ContentProps) {
  const text = useMemo(() => (isText(data) ? new TextDecoder().decode(data) : null), [data]);
  const pretty = useMemo(
    // Servers often send JSON under another type.
    () => (text !== null && /^\s*[[{]/.test(text) ? prettyJson(text) : null),
    [text],
  );
  const modes: Mode[] = [];
  if (special) modes.push("special");
  if (mime.startsWith("image/")) modes.push("image");
  if (pretty !== null) modes.push("pretty");
  if (text !== null) modes.push("text");
  modes.push("hex");
  const [chosen, setChosen] = useState<Mode | null>(null);
  const mode = chosen && modes.includes(chosen) ? chosen : modes[0]!;
  const visible = mode === "pretty" ? pretty : mode === "text" ? text : null;
  useEffect(() => onText?.(visible), [onText, visible]);
  return (
    <>
      <div className="modes" role="group" aria-label="Show as">
        {modes.map((name) => (
          <button key={name} aria-pressed={name === mode} onClick={() => setChosen(name)}>
            {name === "special" ? special?.name : name === "pretty" ? "JSON" : name[0]!.toUpperCase() + name.slice(1)}
          </button>
        ))}
      </div>
      {mode === "special" && special?.content}
      {mode === "image" && <Picture data={data} mime={mime} />}
      {mode === "hex" && <Hex data={data} />}
      {mode === "pretty" && <Code text={pretty ?? ""} mime="application/json" />}
      {mode === "text" && <Code text={text ?? ""} mime={mime} />}
    </>
  );
}

function Picture({ data, mime }: { data: Uint8Array; mime: string }) {
  const [url, setUrl] = useState<string>();
  const [broken, setBroken] = useState(false);
  useEffect(() => {
    const url = URL.createObjectURL(new Blob([data.slice()], { type: mime }));
    setUrl(url);
    setBroken(false);
    return () => URL.revokeObjectURL(url);
  }, [data, mime]);
  if (broken) return <p className="empty">This image cannot be shown.</p>;
  return (
    <div className="picture">
      {url && <img src={url} alt="Content of the response" onError={() => setBroken(true)} />}
    </div>
  );
}

const HEX_HEIGHT = 18;

function Hex({ data }: { data: Uint8Array }) {
  const scroller = useRef<HTMLDivElement>(null);
  const { indexes, total, top } = useRows(scroller, Math.ceil(data.length / 16), HEX_HEIGHT);
  return (
    <div className="hex" ref={scroller} tabIndex={0}>
      <div style={{ height: total, position: "relative" }}>
        {indexes.map((index) => {
          const line = hexLine(data, index);
          return (
            <pre key={index} style={{ transform: `translateY(${top(index)}px)` }}>
              <i>{line.offset}</i> {line.hex}  <b>{line.text}</b>
            </pre>
          );
        })}
      </div>
    </div>
  );
}

const highlight = HighlightStyle.define([
  { tag: [tags.propertyName, tags.attributeName], color: "var(--code-name)" },
  { tag: [tags.string, tags.attributeValue], color: "var(--code-string)" },
  { tag: [tags.number, tags.bool, tags.null], color: "var(--code-number)" },
  { tag: [tags.keyword, tags.tagName], color: "var(--code-keyword)" },
  { tag: tags.comment, color: "var(--muted)" },
]);

const LANGUAGES: [RegExp, () => Extension][] = [
  [/json/, json],
  [/javascript|ecmascript/, () => javascript()],
  [/css/, css],
  [/html/, () => html()],
  [/xml/, () => xml()],
];

/** Highlighting a longer text would take too long. */
const MAX_HIGHLIGHTED = 1_000_000;

/** To read a text, not to change it. */
export function viewer(text: string, mime: string, label: string): Extension[] {
  const language = LANGUAGES.find(([type]) => type.test(mime))?.[1];
  return [
    EditorState.readOnly.of(true),
    EditorView.contentAttributes.of({ "aria-label": label, tabindex: "0" }),
    EditorView.editable.of(false),
    EditorView.lineWrapping,
    lineNumbers(),
    // The browser would choose only the lines in view.
    keymap.of([
      {
        key: "Mod-a",
        run: (view) => {
          view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
          return true;
        },
      },
    ]),
    search({ top: true }),
    keymap.of(searchKeymap),
    syntaxHighlighting(highlight),
    language && text.length <= MAX_HIGHLIGHTED ? language() : [],
  ];
}

export function Code({ text, mime }: { text: string; mime: string }) {
  const parent = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!parent.current) return;
    const view = new EditorView({
      parent: parent.current,
      state: EditorState.create({
        doc: text,
        extensions: viewer(text, mime, "Content"),
      }),
    });
    return () => view.destroy();
  }, [text, mime]);
  return <div className="code" ref={parent} />;
}
