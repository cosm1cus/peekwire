import type { Actions } from "./App";
import type { Backend, Status, Trust } from "./api";

interface Props {
  backend: Backend;
  actions: Actions;
  status: Status | null;
  trust: Trust | null;
  onPhones(): void;
}

/** Shown while the list is empty: the steps that make traffic appear. */
export function Setup({ backend, actions, status, trust, onPhones }: Props) {
  if (!status) return <div className="setup" />;
  const trusted = trust !== null && trust !== "untrusted";
  const address = status.address ?? `127.0.0.1:${status.port}`;
  // The curl of Windows wants to ask the issuer whether a certificate was revoked.
  const curl = status.certificatePath.includes("\\") ? "curl.exe --ssl-revoke-best-effort" : "curl";
  return (
    <div className="setup">
      <h1>{trusted && status.systemProxy ? "Waiting for traffic" : "See your traffic"}</h1>
      <ol>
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
        <li className={status.systemProxy ? "done" : undefined}>
          <h2>Turn on the system proxy</h2>
          <p>
            Browsers and most apps then go through PeekWire. Your old settings return when you
            close it.
          </p>
          <button
            className="primary"
            disabled={
              actions.busy || status.systemProxy || !status.address || !status.systemProxySupported
            }
            onClick={() => void actions.run(() => backend.setSystemProxy(true))}
          >
            {status.systemProxy ? "On" : "Turn on"}
          </button>
        </li>
      </ol>
      <p>
        A phone or a tablet? <button onClick={onPhones}>Connect a phone</button>
      </p>
      <p>Only one command line tool? Start it like this instead:</p>
      <pre>{`${curl} -x http://${address} --cacert "${status.certificatePath}" https://example.com`}</pre>
    </div>
  );
}
