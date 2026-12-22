import { useState } from "react";
import type { Query } from "./filter";
import type { Group, View } from "./traffic";

interface Props {
  width: number;
  view: View;
  onQuery(query: Query): void;
}

export function Sidebar({ width, view, onQuery }: Props) {
  const { query } = view;
  return (
    <nav className="sidebar" style={{ width }} aria-label="Sources">
      {view.sources.length > 0 && (
        <Groups
          title="Files"
          groups={view.sources}
          chosen={query.source}
          onChoose={(source) => onQuery({ ...query, source })}
        />
      )}
      <Groups
        title="Apps"
        groups={view.apps}
        chosen={query.app}
        onChoose={(app) => onQuery({ ...query, app })}
      />
      <Groups
        title="Hosts"
        groups={view.hosts}
        chosen={query.host}
        onChoose={(host) => onQuery({ ...query, host })}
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
}

function Groups({ title, groups, chosen, onChoose }: GroupsProps) {
  const [search, setSearch] = useState("");
  const found = groups.filter((g) => g.name.toLowerCase().includes(search.toLowerCase()));
  const shown = found.slice(0, MAX_SHOWN);
  return (
    <section>
      <h2>
        {title} <small>{groups.length}</small>
      </h2>
      {groups.length > 12 && (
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
