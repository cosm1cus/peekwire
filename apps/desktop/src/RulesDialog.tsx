import { useEffect, useRef, useState } from "react";
import type { Actions } from "./App";
import type { Backend, Rule, Rules } from "./api";
import { Menu } from "./Menu";
import { RuleForm } from "./RuleForm";
import { describe, KINDS, newAction, newRule, placeFor } from "./rules";

interface Props {
  backend: Backend;
  actions: Actions;
  rules: Rules;
  /** Start with this rule, which may be a new one. */
  edit: Rule | null;
  /** What to know about it. */
  note: string | null;
  onClose(): void;
}

export function RulesDialog({ backend, actions, rules, edit, note, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [editing, setEditing] = useState(edit);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => dialog.current?.showModal(), []);

  // The notice of the window is behind this dialog.
  const act = (work: () => Promise<void>) =>
    void actions.run(async () => {
      setError(null);
      await work().catch((reason) => setError(String(reason)));
    });

  return (
    <dialog
      ref={dialog}
      className="rules"
      onClose={onClose}
      onCancel={(event) => {
        // Escape leaves the form first.
        if (!editing || edit) return;
        event.preventDefault();
        setEditing(null);
      }}
      aria-label="Rules"
    >
      {editing ? (
        <RuleForm
          backend={backend}
          rule={editing}
          note={note}
          onSave={async (rule) => {
            await backend.saveRule(rule);
            if (edit) onClose();
            else setEditing(null);
          }}
          onCancel={() => (edit ? onClose() : setEditing(null))}
        />
      ) : (
        <>
          <div className="title">
            <h1>Rules</h1>
            <button
              className="switch"
              role="switch"
              aria-checked={rules.enabled}
              disabled={actions.busy}
              onClick={() => act(() => backend.enableRules(!rules.enabled))}
            >
              {rules.enabled ? "On" : "Off"} <i aria-hidden="true" />
            </button>
          </div>
          {(error ?? rules.problem) && (
            <p className="error" role="alert">
              {error ?? rules.problem}
            </p>
          )}
          {rules.rules.length === 0 ? (
            <dl className="kinds">
              {KINDS.map(([kind, name, explanation]) => (
                <div key={kind}>
                  <dt>
                    <button onClick={() => setEditing(newRule(newAction(kind)))}>{name}</button>
                  </dt>
                  <dd>{explanation}</dd>
                </div>
              ))}
            </dl>
          ) : (
            <>
              <p className="hint">They work from top to bottom.</p>
              <div className={rules.enabled ? "rule-list" : "rule-list off"}>
                {KINDS.map(([kind, name]) => {
                  const list = rules.rules.filter((rule) => rule.kind === kind);
                  return (
                    list.length > 0 && (
                      <section key={kind} aria-label={name}>
                        <h2>{name}</h2>
                        <ul>
                          {list.map((rule) => (
                            <Row
                              key={rule.id}
                              rule={rule}
                              rules={rules}
                              busy={actions.busy}
                              onEnable={(on) => act(() => backend.enableRule(rule.id, on))}
                              onEdit={() => setEditing(rule)}
                              onMove={(to) => act(() => backend.moveRule(rule.id, to))}
                              onDelete={() => act(() => backend.deleteRule(rule.id))}
                            />
                          ))}
                        </ul>
                      </section>
                    )
                  );
                })}
              </div>
            </>
          )}
          <footer>
            {rules.rules.length > 0 && (
              <Menu
                label="New rule"
                items={KINDS.map(([kind, name]) => [
                  name,
                  () => setEditing(newRule(newAction(kind))),
                ])}
              />
            )}
            <span className="spacer" />
            <button onClick={onClose}>Close</button>
          </footer>
        </>
      )}
    </dialog>
  );
}

interface RowProps {
  rule: Rule;
  rules: Rules;
  busy: boolean;
  onEnable(on: boolean): void;
  onEdit(): void;
  onMove(to: number): void;
  onDelete(): void;
}

function Row({ rule, rules, busy, onEnable, onEdit, onMove, onDelete }: RowProps) {
  const reason = rules.wrong.find(([id]) => id === rule.id)?.[1];
  const [up, down] = [placeFor(rules.rules, rule, -1), placeFor(rules.rules, rule, 1)];
  const title = rule.name || rule.match.url;
  const { methods } = rule.match;
  return (
    <li>
      <input
        type="checkbox"
        aria-label={`Use ${title}`}
        checked={rule.enabled}
        disabled={busy}
        onChange={(event) => onEnable(event.target.checked)}
      />
      <button className="rule" onClick={onEdit} title="Edit">
        <span>
          {rule.name && <b>{rule.name}</b>}
          <code>
            {methods.length > 0 && `${methods.join(", ")} `}
            {rule.match.url}
          </code>
          {rule.byAi && <small>made by AI</small>}
        </span>
        <small>{describe(rule)}</small>
        {reason && <small className="error">Does nothing: {reason}</small>}
      </button>
      <button
        aria-label={`Move ${title} up`}
        disabled={busy || up === null}
        onClick={() => up !== null && onMove(up)}
      >
        ↑
      </button>
      <button
        aria-label={`Move ${title} down`}
        disabled={busy || down === null}
        onClick={() => down !== null && onMove(down)}
      >
        ↓
      </button>
      <button aria-label={`Delete ${title}`} disabled={busy} onClick={onDelete}>
        ✕
      </button>
    </li>
  );
}
