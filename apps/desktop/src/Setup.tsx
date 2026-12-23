import type { Actions } from "./App";
import type { Backend, Status, Trust } from "./api";
import type { Item } from "./Menu";

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status | null;
  trust: Trust | null;
  onPhones(): void;
  programs: Item[];
  /** The user waits for this one. */
  app: string | null;
  onApp(): void;
}

/** Shown while the list is empty: the steps that make traffic appear. */
export function Setup({ backend, actions, status, trust, onPhones, programs, app, onApp }: Props) {
  if (!status) return <div className="setup" />;
  const trusted = trust !== null && trust !== "untrusted";
  const ready = trusted && status.systemProxy;
  return (
    <div className="setup">
      <h1>{!ready ? "See your traffic" : app ? `Waiting for ${app}` : "Waiting for traffic"}</h1>
      {ready && (
        <div className="next">
          <p>
            Open the app you want to look at. If it was already open, quit it and open it again.
          </p>
          <button className="primary" onClick={onApp}>
            Choose one app…
          </button>
        </div>
      )}
      <ol>
        {trusted && trust !== "notInBrowsers" ? (
          <li className="done">Certificate trusted</li>
        ) : (
        <li className={trusted ? "done" : undefined}>
          <h2>Trust the certificate</h2>
          <p>
            PeekWire signs the pages it decrypts with a certificate made on this computer. Its key
            never leaves it. Your system will ask you to confirm.
          </p>
          <button
            className="primary"
            disabled={actions.busy || trusted}
            onClick={() => void actions.run(() => backend.installCertificate())}
          >
            {trusted ? "Trusted" : "Trust certificate"}
          </button>
          {trust === "notInBrowsers" && (
            <p className="hint">
              Chrome does not trust it yet. Install <code>certutil</code> (package{" "}
              <code>libnss3-tools</code> or <code>nss-tools</code>), then trust it again.
            </p>
          )}
        </li>
        )}
        {status.systemProxy ? (
          <li className="done">System proxy on</li>
        ) : (
        <li>
          <h2>Turn on the system proxy</h2>
          <p>
            Browsers and most apps then go through PeekWire. Your old settings return when you
            close it.
          </p>
          {status.systemProxySupported && (
            <p>
              <label className="check">
                <input
                  type="checkbox"
                  checked={status.restoreAtLogin}
                  disabled={actions.busy}
                  onChange={(event) => {
                    const on = event.target.checked;
                    void actions.run(() => backend.setRestoreAtLogin(on));
                  }}
                />
                Also bring them back after a power cut, when you sign in again
              </label>
            </p>
          )}
          <button
            className="primary"
            disabled={actions.busy || !status.address || !status.systemProxySupported}
            onClick={() => void actions.run(() => backend.setSystemProxy(true))}
          >
            Turn on
          </button>
        </li>
        )}
      </ol>
      <h2>Or look at one program</h2>
      <p>
        It starts with settings of its own and goes through PeekWire. The rest of the computer stays
        as it is.
      </p>
      <div className="programs">
        {programs.map(([name, start]) => (
          <button key={name} disabled={actions.busy || !status.address} onClick={start}>
            {name}
          </button>
        ))}
      </div>
      <p>
        A phone or a tablet? <button onClick={onPhones}>Connect a phone</button>
      </p>
    </div>
  );
}
