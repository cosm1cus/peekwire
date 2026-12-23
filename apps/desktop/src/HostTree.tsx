import { type KeyboardEvent, useMemo, useState } from "react";
import { type AppHosts, covers } from "./hosts";

interface Props {
  apps: AppHosts[];
  /** Addresses and patterns that are allowed. */
  allowed: string[];
  onChange(allowed: string[]): void;
}

/** Recorded apps and the hosts of each, to be ticked. */
export function HostTree({ apps, allowed, onChange }: Props) {
  const [search, setSearch] = useState("");
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());

  /** By which pattern each host is allowed already. */
  const patterns = useMemo(() => {
    const wild = allowed.filter((pattern) => pattern.includes("*"));
    const found = new Map<string, string>();
    for (const { hosts } of apps) {
      for (const { name } of hosts) {
        const pattern = found.has(name) ? undefined : wild.find((one) => covers(one, name));
        if (pattern) found.set(name, pattern);
      }
    }
    return found;
  }, [apps, allowed]);
  const exact = new Set(allowed.map((name) => name.toLowerCase()));
  const isAllowed = (name: string) => patterns.has(name) || exact.has(name.toLowerCase());

  const add = (names: string[]) => onChange([...allowed, ...names.filter((name) => !isAllowed(name))]);
  const remove = (names: string[]) => {
    const gone = new Set(names.map((name) => name.toLowerCase()));
    onChange(allowed.filter((name) => !gone.has(name.toLowerCase())));
  };
  const setOpenApp = (app: string, wanted: boolean) => {
    const next = new Set(open);
    if (wanted) next.add(app);
    else next.delete(app);
    setOpen(next);
  };

  const wanted = search.trim().toLowerCase();
  const shown = apps.flatMap((one) => {
    if (one.app.toLowerCase().includes(wanted)) return [{ ...one, found: one.hosts }];
    const found = one.hosts.filter(({ name }) => name.includes(wanted));
    return found.length > 0 ? [{ ...one, found }] : [];
  });

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    const target = event.target as HTMLElement;
    const app = target.closest<HTMLElement>("[data-app]")?.dataset.app;
    if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      const boxes = [...event.currentTarget.querySelectorAll<HTMLElement>("input:not(:disabled)")];
      const at = boxes.indexOf(target) + (event.key === "ArrowDown" ? 1 : -1);
      boxes[Math.min(Math.max(at, 0), boxes.length - 1)]?.focus();
    } else if (app && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
      setOpenApp(app, event.key === "ArrowRight");
      if (event.key === "ArrowLeft") {
        target.closest("[data-app]")?.querySelector<HTMLElement>("input")?.focus();
      }
    } else return;
    event.preventDefault();
  };

  if (apps.length === 0) {
    return <p className="hint">No traffic yet. Record some, or type an address.</p>;
  }
  return (
    <>
      <input
        type="search"
        className="tree-search"
        aria-label="Find an app or a host"
        placeholder="Find an app or a host"
        spellCheck={false}
        value={search}
        onChange={(event) => setSearch(event.target.value)}
        onKeyDown={(event) => event.key === "Enter" && event.preventDefault()}
      />
      <ul className="tree" onKeyDown={onKeyDown} aria-label="Recorded apps and their hosts">
        {shown.map(({ app, hosts, found }) => {
          const names = hosts.map(({ name }) => name);
          const ticked = names.filter(isAllowed).length;
          const free = names.filter((name) => !patterns.has(name));
          const isOpen = open.has(app) || (wanted !== "" && found.length < hosts.length);
          return (
            <li key={app} data-app={app}>
              <div>
                <button
                  type="button"
                  className="fold"
                  tabIndex={-1}
                  aria-expanded={isOpen}
                  aria-label={`Hosts of ${app}`}
                  onClick={() => setOpenApp(app, !isOpen)}
                >
                  {isOpen ? "▾" : "▸"}
                </button>
                <label className="check">
                  <input
                    type="checkbox"
                    checked={ticked === names.length}
                    disabled={free.length === 0}
                    ref={(box) => {
                      if (box) box.indeterminate = ticked > 0 && ticked < names.length;
                    }}
                    onChange={() => (ticked === names.length ? remove(free) : add(names))}
                  />
                  <span>{app}</span>
                  <small>
                    {ticked > 0 && ticked < names.length
                      ? `${ticked} of ${names.length} hosts`
                      : `${names.length} ${names.length === 1 ? "host" : "hosts"}`}
                  </small>
                </label>
              </div>
              {isOpen && (
                <ul>
                  {found.map(({ name, count }) => {
                    const pattern = patterns.get(name);
                    return (
                      <li key={name}>
                        <label className="check">
                          <input
                            type="checkbox"
                            checked={isAllowed(name)}
                            disabled={pattern !== undefined}
                            onChange={(event) => (event.target.checked ? add([name]) : remove([name]))}
                          />
                          <code>{name}</code>
                          <small>{pattern ? `allowed by ${pattern}` : count}</small>
                        </label>
                      </li>
                    );
                  })}
                </ul>
              )}
            </li>
          );
        })}
        {shown.length === 0 && <li className="hint">Nothing with this name was recorded.</li>}
      </ul>
    </>
  );
}
