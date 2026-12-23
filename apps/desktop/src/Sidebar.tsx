import { type MouseEvent, useState } from "react";
import type { Query } from "./filter";
import type { Group, View } from "./traffic";

interface Props {
  width: number;
  view: View;
  onQuery(query: Query): void;
  onAppMenu(event: MouseEvent, app: string): void;
  onHostMenu(event: MouseEvent, host: string): void;
}

export function Sidebar({ width, view, onQuery, onAppMenu, onHostMenu }: Props) {
  const { query } = view;
  return (
    <nav className="sidebar" style={{ width }} aria-label="Sources">
      <Groups
        title="Files"
        groups={view.sources}
        chosen={query.source}
        onChoose={(source) => onQuery({ ...query, source })}
      />
      <Groups
        title="Apps"
        groups={view.apps}
        chosen={query.app}
        onChoose={(app) => onQuery({ ...query, app })}
        onMenu={onAppMenu}
      />
      <Groups
        title={query.app === null ? "Hosts" : `Hosts of ${query.app}`}
        groups={view.hosts}
        chosen={query.host}
        onChoose={(host) => onQuery({ ...query, host })}
        onMenu={onHostMenu}
      />
    </nav>
  );
}

/** More would make the list slow, and nobody scrolls that far. */
const MAX_SHOWN = 300;

interface GroupsProps {
  title: string;
  groups: Group[];
  chosen: string | null;
  onChoose(name: string | null): void;
  onMenu?(event: MouseEvent, name: string): void;
}

function Groups({ title, groups, chosen, onChoose, onMenu }: GroupsProps) {
  const [search, setSearch] = useState("");
  if (groups.length === 0) return null;
  const canSearch = groups.length > 12;
  const wanted = canSearch ? search.toLowerCase() : "";
  const found = groups.filter((g) => g.name.toLowerCase().includes(wanted));
  const shown = found.slice(0, MAX_SHOWN);
  return (
    <section>
      <h2>
        {title} <small>{groups.length}</small>
      </h2>
      {canSearch && (
        <input
          type="search"
          placeholder={`Find in ${title.toLowerCase()}`}
          aria-label={`Find in ${title.toLowerCase()}`}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
      )}
      <ul>
        {shown.map(({ name, count }) => (
          <li key={name}>
            <button
              aria-pressed={chosen === name}
              title={name}
              onClick={() => onChoose(chosen === name ? null : name)}
              onContextMenu={onMenu && ((event) => onMenu(event, name))}
            >
              <span>{name}</span>
              <small>{count}</small>
            </button>
          </li>
        ))}
      </ul>
      {found.length > shown.length && <p>{found.length - shown.length} more. Use the search.</p>}
    </section>
  );
}
