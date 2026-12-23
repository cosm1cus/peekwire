import { type ReactNode, useState } from "react";
import type { Backend, ChangeKind, Edit, Rule, RuleAction } from "./api";
import { formatHeaders, parseHeaders } from "./format";
import { CHANGES, changeTo, FIELDS, isForHost, KINDS, SPEEDS } from "./rules";

interface Props {
  backend: Backend;
  rule: Rule;
  /** What to know about it before it is saved. */
  note: string | null;
  /** Failures are shown here. */
  onSave(rule: Rule): Promise<void>;
  onCancel(): void;
}

type Of<K extends RuleAction["kind"]> = Rule & Extract<RuleAction, { kind: K }>;

export function RuleForm({ backend, rule: start, note, onSave, onCancel }: Props) {
  const [rule, setRule] = useState(start);
  const [methods, setMethods] = useState(start.match.methods.join(", "));
  const [headers, setHeaders] = useState(
    start.kind === "mapLocal" ? formatHeaders(start.headers) : "",
  );
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [, name, explanation] = KINDS.find(([kind]) => kind === rule.kind)!;
  const parsed = parseHeaders(headers);

  const save = async () => {
    if (saving || parsed.wrong !== null) return;
    setSaving(true);
    setError(null);
    const list = methods.split(/[\s,]+/).filter(Boolean);
    const match = { ...rule.match, methods: list.map((method) => method.toUpperCase()) };
    const complete: Rule = { ...rule, match };
    if (complete.kind === "mapLocal") complete.headers = parsed.headers;
    try {
      await onSave(complete);
    } catch (reason) {
      setError(String(reason));
      setSaving(false);
    }
  };

  let fields: ReactNode = null;
  switch (rule.kind) {
    case "mapRemote":
      fields = <MapRemote rule={rule} onChange={setRule} />;
      break;
    case "mapLocal":
      fields = (
        <MapLocal
          backend={backend}
          rule={rule}
          headers={headers}
          wrong={parsed.wrong}
          onHeaders={setHeaders}
          onChange={setRule}
        />
      );
      break;
    case "rewrite":
      fields = <Rewrite rule={rule} onChange={setRule} />;
      break;
    case "script":
      fields = (
        <label>
          Script
          <textarea
            className="script"
            rows={14}
            spellCheck={false}
            value={rule.source}
            onChange={(event) => setRule({ ...rule, source: event.target.value })}
          />
          <small>
            A request has method, url, headers and body. A response has status, headers and body.
            Bodies are text. What console.log prints is shown with the request.
          </small>
        </label>
      );
      break;
    case "breakpoint":
      fields = (
        <fieldset>
          <legend>Stop</legend>
          {(["request", "response"] as const).map((side) => (
            <label key={side} className="check">
              <input
                type="checkbox"
                checked={rule[side]}
                onChange={(event) => setRule({ ...rule, [side]: event.target.checked })}
              />
              {side === "request" ? "Requests, before they are sent" : "Responses"}
            </label>
          ))}
        </fieldset>
      );
      break;
    case "dns":
      fields = (
        <label>
          IP address
          <input
            className="code-input"
            spellCheck={false}
            value={rule.address}
            onChange={(event) => setRule({ ...rule, address: event.target.value.trim() })}
          />
        </label>
      );
      break;
    case "throttle":
      fields = <Throttle rule={rule} onChange={setRule} />;
  }

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void save();
      }}
    >
      <h1>
        {rule.id === 0 ? "New rule" : "Edit rule"}: {name}
      </h1>
      <p>{explanation}</p>
      {note && <p className="warning" role="status">{note}</p>}
      <label>
        {isForHost(rule.kind) ? "Host" : rule.match.regex ? "Regular expression" : "Address"}
        <input
          className="code-input"
          spellCheck={false}
          autoFocus
          placeholder={isForHost(rule.kind) ? "api.example.com" : "api.example.com/users/*"}
          value={rule.match.url}
          onChange={(event) =>
            setRule({ ...rule, match: { ...rule.match, url: event.target.value } })
          }
        />
        <small>
          {rule.match.regex
            ? "It is looked for in the whole address, including the query."
            : isForHost(rule.kind)
              ? "* stands for any characters."
              : "* stands for any characters. Without a path, it is about everything on the host."}
        </small>
      </label>
      {!isForHost(rule.kind) && (
        <div className="fields">
          <label>
            Methods
            <input
              className="code-input"
              spellCheck={false}
              placeholder="All"
              value={methods}
              onChange={(event) => setMethods(event.target.value)}
            />
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={rule.match.regex}
              onChange={(event) =>
                setRule({ ...rule, match: { ...rule.match, regex: event.target.checked } })
              }
            />
            Regular expression
          </label>
        </div>
      )}
      {fields}
      <label>
        Name
        <input
          className="code-input"
          placeholder="Optional"
          value={rule.name}
          onChange={(event) => setRule({ ...rule, name: event.target.value })}
        />
      </label>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <footer>
        <span className="spacer" />
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
        <button className="primary" disabled={saving || parsed.wrong !== null}>
          Save
        </button>
      </footer>
    </form>
  );
}

function MapRemote({ rule, onChange }: { rule: Of<"mapRemote">; onChange(rule: Rule): void }) {
  return (
    <label>
      New address
      <input
        className="code-input"
        spellCheck={false}
        placeholder="http://localhost:3000"
        value={rule.to}
        onChange={(event) => onChange({ ...rule, to: event.target.value.trim() })}
      />
      <small>
        {rule.match.regex
          ? "$1 stands for the first group."
          : "Without a path, only the server changes. With one, it takes the place of the part before *."}
      </small>
    </label>
  );
}

interface MapLocalProps {
  backend: Backend;
  rule: Of<"mapLocal">;
  headers: string;
  wrong: number | null;
  onHeaders(headers: string): void;
  onChange(rule: Rule): void;
}

function MapLocal({ backend, rule, headers, wrong, onHeaders, onChange }: MapLocalProps) {
  const file = "file" in rule.body ? rule.body.file : null;
  const text = "text" in rule.body ? rule.body.text : null;
  // Kept while the other kind is chosen.
  const [last, setLast] = useState({ file: file ?? "", text: text ?? "" });
  const setBody = (body: { file: string } | { text: string }) => {
    setLast({ ...last, ...body });
    onChange({ ...rule, body });
  };
  const choose = async (folder: boolean) => {
    const path = await backend.choosePath(folder);
    if (path !== null) setBody({ file: path });
  };
  return (
    <>
      <div className="fields">
        <Amount
          label="Status"
          value={rule.status}
          onChange={(status) => onChange({ ...rule, status })}
        />
      </div>
      <label>
        Headers
        <textarea
          rows={3}
          spellCheck={false}
          aria-invalid={wrong !== null}
          value={headers}
          onChange={(event) => onHeaders(event.target.value)}
        />
      </label>
      {wrong !== null && (
        <p className="hint">Line {wrong} needs a name and a colon, such as Accept: text/html</p>
      )}
      <div className="modes" role="group" aria-label="Body">
        <b>Body</b>
        <button
          type="button"
          aria-pressed={text !== null}
          onClick={() => setBody({ text: last.text })}
        >
          Text
        </button>
        <button
          type="button"
          aria-pressed={file !== null}
          onClick={() => setBody({ file: last.file })}
        >
          File or folder
        </button>
      </div>
      {text !== null ? (
        <textarea
          aria-label="Text of the body"
          rows={8}
          spellCheck={false}
          value={text}
          onChange={(event) => setBody({ text: event.target.value })}
        />
      ) : (
        <>
          <div className="address">
            <input
              aria-label="Path"
              className="path"
              spellCheck={false}
              value={file ?? ""}
              onChange={(event) => setBody({ file: event.target.value })}
            />
            <button type="button" onClick={() => void choose(false)}>
              File…
            </button>
            <button type="button" onClick={() => void choose(true)}>
              Folder…
            </button>
          </div>
          <p className="hint">
            In a folder, the part of the address that * stands for is looked up. Files are read
            again for every request.
          </p>
        </>
      )}
    </>
  );
}

function Rewrite({ rule, onChange }: { rule: Of<"rewrite">; onChange(rule: Rule): void }) {
  const { edits } = rule;
  const put = (index: number, edit: Edit) =>
    onChange({ ...rule, edits: edits.map((old, i) => (i === index ? edit : old)) });
  return (
    <fieldset>
      <legend>Changes</legend>
      <ul className="edits">
        {edits.map((edit, index) => (
          // They have no identity besides their place.
          <li key={index}>
            <Change edit={edit} onChange={(next) => put(index, next)} />
            <button
              type="button"
              aria-label="Remove this change"
              onClick={() => onChange({ ...rule, edits: edits.filter((_, i) => i !== index) })}
            >
              ✕
            </button>
          </li>
        ))}
      </ul>
      <button
        type="button"
        onClick={() => {
          const last = edits.at(-1);
          const edit = changeTo(
            { on: "request", change: "setHeader" },
            last?.on ?? "request",
            "setHeader",
          );
          onChange({ ...rule, edits: [...edits, edit] });
        }}
      >
        Add a change
      </button>
    </fieldset>
  );
}

const PLACEHOLDERS = { name: "Name", value: "Value", find: "Find", status: "Status" };

function Change({ edit, onChange }: { edit: Edit; onChange(edit: Edit): void }) {
  return (
    <>
      <select
        aria-label="Change"
        value={`${edit.on} ${edit.change}`}
        onChange={(event) => {
          const [on, change] = event.target.value.split(" ") as [Edit["on"], ChangeKind];
          onChange(changeTo(edit, on, change));
        }}
      >
        {CHANGES.map(([on, list]) => (
          <optgroup key={on} label={on === "request" ? "Request" : "Response"}>
            {list.map(([change, name]) => (
              <option key={change} value={`${on} ${change}`}>
                {name} {on === "response" && "(response)"}
              </option>
            ))}
          </optgroup>
        ))}
      </select>
      {FIELDS[edit.change].map((field) =>
        field === "status" ? (
          <Amount
            key={field}
            label="Status"
            hideLabel
            value={edit.status ?? 200}
            onChange={(status) => onChange({ ...edit, status })}
          />
        ) : edit.change === "setBody" ? (
          <textarea
            key={field}
            aria-label="Body"
            rows={3}
            spellCheck={false}
            value={edit.value ?? ""}
            onChange={(event) => onChange({ ...edit, value: event.target.value })}
          />
        ) : (
          <input
            key={field}
            aria-label={PLACEHOLDERS[field]}
            placeholder={field === "value" && edit.find !== undefined ? "Replace with" : PLACEHOLDERS[field]}
            spellCheck={false}
            value={edit[field] ?? ""}
            onChange={(event) => onChange({ ...edit, [field]: event.target.value })}
          />
        ),
      )}
      {edit.find !== undefined && (
        <label className="check" title="Regular expression. $1 stands for its first group.">
          <input
            type="checkbox"
            checked={edit.regex ?? false}
            onChange={(event) => onChange({ ...edit, regex: event.target.checked })}
          />
          Regex
        </label>
      )}
    </>
  );
}

function Throttle({ rule, onChange }: { rule: Of<"throttle">; onChange(rule: Rule): void }) {
  const isLike = ([, download, upload, delay]: (typeof SPEEDS)[number]) =>
    rule.downloadKbps === download && rule.uploadKbps === upload && rule.delayMs === delay;
  return (
    <>
      <div className="modes" role="group" aria-label="Network">
        {SPEEDS.map((speed) => (
          <button
            key={speed[0]}
            type="button"
            aria-pressed={isLike(speed)}
            onClick={() => {
              const [, downloadKbps, uploadKbps, delayMs] = speed;
              onChange({ ...rule, downloadKbps, uploadKbps, delayMs });
            }}
          >
            {speed[0]}
          </button>
        ))}
      </div>
      <div className="fields">
        <Amount
          label="Delay, ms"
          value={rule.delayMs}
          onChange={(delayMs) => onChange({ ...rule, delayMs })}
        />
        <Amount
          label="Download, kbit/s"
          value={rule.downloadKbps}
          onChange={(downloadKbps) => onChange({ ...rule, downloadKbps })}
        />
        <Amount
          label="Upload, kbit/s"
          value={rule.uploadKbps}
          onChange={(uploadKbps) => onChange({ ...rule, uploadKbps })}
        />
      </div>
      <p className="hint">0 means no limit. All matching requests share the speed.</p>
    </>
  );
}

interface AmountProps {
  label: string;
  hideLabel?: boolean;
  value: number;
  onChange(value: number): void;
}

/** Whole numbers. An empty field counts as 0. */
function Amount({ label, hideLabel, value, onChange }: AmountProps) {
  const input = (
    <input
      inputMode="numeric"
      aria-label={label}
      value={value === 0 ? "" : value}
      placeholder="0"
      onChange={(event) => onChange(Number(event.target.value.replace(/\D/g, "").slice(0, 9)))}
    />
  );
  return hideLabel ? (
    input
  ) : (
    <label>
      {label}
      {input}
    </label>
  );
}
