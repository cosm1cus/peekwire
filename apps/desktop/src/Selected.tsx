import type { Summary } from "./api";
import { count } from "./copying";
import { size } from "./format";
import { type Entry, Menu } from "./Menu";

interface Props {
  height: number;
  /** More than one. */
  flows: Summary[];
  copyItems: Entry[];
  onSave(): void;
  /** If they can be compared. */
  onCompare: (() => void) | undefined;
  onClose(): void;
}

/** Takes the place of the details while several requests are chosen. */
export function Selected({ height, flows, copyItems, onSave, onCompare, onClose }: Props) {
  const hosts = new Set(flows.map((flow) => flow.host)).size;
  const bytes = flows.reduce((sum, flow) => sum + flow.responseSize, 0);
  return (
    <section className="detail" style={{ height }} aria-label="Selected requests">
      <div className="detail-head">
        <b className="spacer">{flows.length} requests selected</b>
        {onCompare && <button onClick={onCompare}>Compare</button>}
        <button onClick={onSave}>Save…</button>
        <Menu label="Copy" items={copyItems} />
        <button onClick={onClose} aria-label="Clear the selection">
          ✕
        </button>
      </div>
      <p className="facts">
        {count(hosts, "host")}  ·  {size(bytes)} received
      </p>
    </section>
  );
}
