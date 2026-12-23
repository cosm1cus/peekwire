import { useEffect, useRef, useState } from "react";
import type { Actions } from "./App";
import type { Backend, Status, Trust } from "./api";
import { ConnectionsSettings } from "./ConnectionsSettings";

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status;
  trust: Trust | null;
  onClose(): void;
}

const TABS = { general: "General", connections: "Connections", protobuf: "Protobuf" } as const;

export function SettingsDialog({ backend, actions, status, trust, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [tab, setTab] = useState<keyof typeof TABS>("general");
  const [port, setPort] = useState(String(status.port));
  const [bypass, setBypass] = useState(status.bypass.join("\n"));
  const [restore, setRestore] = useState(status.restoreAtLogin);
  const trusted = trust !== null && trust !== "untrusted";

  useEffect(() => dialog.current?.showModal(), []);

  const hosts = bypass.split(/[\s,]+/).filter(Boolean);
  const validPort = /^\d+$/.test(port) && Number(port) >= 1 && Number(port) <= 65535;

  const save = () =>
    actions.run(async () => {
      onClose();
      if (restore !== status.restoreAtLogin) await backend.setRestoreAtLogin(restore);
      if (hosts.join() !== status.bypass.join()) await backend.setBypass(hosts);
      if (Number(port) !== status.port || !status.address) await backend.setPort(Number(port));
    });

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="Settings">
      <h1>Settings</h1>
      <div className="modes" role="tablist" aria-label="Settings">
        {(Object.keys(TABS) as (keyof typeof TABS)[]).map((key) => (
          <button key={key} role="tab" aria-selected={key === tab} onClick={() => setTab(key)}>
            {TABS[key]}
          </button>
        ))}
      </div>
      {tab !== "general" && (
        <>
          <ConnectionsSettings key={tab} part={tab} backend={backend} actions={actions} />
          <footer>
            <span className="spacer" />
            <button onClick={onClose}>Close</button>
          </footer>
        </>
      )}
      <form
        hidden={tab !== "general"}
        method="dialog"
        onSubmit={(event) => {
          event.preventDefault();
          if (validPort) void save();
        }}
      >
        <label>
          Port
          <input
            inputMode="numeric"
            value={port}
            aria-invalid={!validPort}
            onChange={(event) => setPort(event.target.value)}
          />
        </label>
        {!validPort && <p className="hint">Choose a number from 1 to 65535.</p>}
        <label>
          Hosts that are not decrypted
          <textarea
            rows={5}
            spellCheck={false}
            placeholder={"bank.example.com\n*.apple.com"}
            value={bypass}
            onChange={(event) => setBypass(event.target.value)}
          />
        </label>
        <p className="hint">
          One per line. Use this for apps that accept only their own certificate. It applies to new
          connections.
        </p>
        {status.systemProxySupported && (
          <>
            <h2>System proxy</h2>
            <label className="check">
              <input
                type="checkbox"
                checked={restore}
                onChange={(event) => setRestore(event.target.checked)}
              />
              Put the old settings back after a power cut
            </label>
            <p className="hint">
              Without this, programs have no internet after a power cut until you open PeekWire. While
              the system proxy is on, PeekWire adds one command to those that run when you sign in. It
              puts the settings back and removes itself.
            </p>
          </>
        )}
        {status.rejected.length > 0 && (
          <>
            <h2>Apps that refuse the certificate</h2>
            <p className="hint">
              They refused it several times, so PeekWire leaves these connections alone. Other apps
              are still decrypted for the same hosts.
            </p>
            <ul className="entries">
              {status.rejected.map((rejected) => (
                <li key={`${rejected.app} ${rejected.host}`}>
                  <span>
                    <code>{rejected.host}</code> <small>{rejected.app ?? "Unknown app"}</small>
                  </span>
                  <button
                    type="button"
                    disabled={actions.busy}
                    onClick={() => void actions.run(() => backend.decryptAgain(rejected))}
                  >
                    Decrypt again
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        <h2>Root certificate</h2>
        <p>
          {trusted ? "Trusted on this computer." : "Not trusted yet, so encrypted pages fail."}
          <br />
          <code>{status.certificatePath}</code>
        </p>
        {trusted ? (
          <button
            type="button"
            disabled={actions.busy}
            onClick={() => void actions.run(() => backend.removeCertificate())}
          >
            Remove certificate
          </button>
        ) : (
          <button
            type="button"
            className="primary"
            disabled={actions.busy}
            onClick={() => void actions.run(() => backend.installCertificate())}
          >
            Trust certificate
          </button>
        )}
        <footer>
          <small>PeekWire {status.version}</small>
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" disabled={!validPort || actions.busy}>
            Save
          </button>
        </footer>
      </form>
    </dialog>
  );
}
