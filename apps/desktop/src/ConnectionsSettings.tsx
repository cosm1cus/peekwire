import { useCallback, useEffect, useState } from "react";
import type { Actions } from "./App";
import type { Backend, Connections, Upstream } from "./api";

interface Props {
  backend: Backend;
  actions: Actions;
}

interface PaneProps {
  backend: Backend;
  busy: boolean;
  connections: Connections;
  /** Returns whether it worked. */
  apply(work: () => Promise<void>): Promise<boolean>;
}

const isPort = (text: string) => /^\d+$/.test(text) && Number(text) >= 1 && Number(text) <= 65535;

/** Settings about other machines. Each part is saved with its own button. */
export function ConnectionsSettings({
  part,
  backend,
  actions,
}: Props & { part: "connections" | "protobuf" }) {
  const [connections, setConnections] = useState<Connections | null>(null);
  const [error, setError] = useState<string | null>(null);
  const read = useCallback(
    async () => setConnections(await backend.connections()),
    [backend],
  );
  useEffect(() => void read(), [read]);

  // The notice of the window is behind this dialog.
  const apply = async (work: () => Promise<void>) => {
    let worked = true;
    await actions.run(async () => {
      setError(null);
      await work().catch((reason) => {
        worked = false;
        setError(String(reason));
      });
      await read();
    });
    return worked;
  };

  if (!connections) return null;
  const pane: PaneProps = { backend, busy: actions.busy, connections, apply };
  return (
    <>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {part === "protobuf" ? (
        <Schemas {...pane} />
      ) : (
        <>
          <OtherProxy {...pane} />
          <ReversePorts {...pane} />
          <Certificates {...pane} />
        </>
      )}
    </>
  );
}

function OtherProxy({ backend, busy, connections, apply }: PaneProps) {
  const saved = connections.upstream;
  const [upstream, setUpstream] = useState<Upstream>(saved);
  const [port, setPort] = useState(saved.port ? String(saved.port) : "");
  const [direct, setDirect] = useState(saved.direct.join("\n"));
  const [password, setPassword] = useState<string | null>(null);
  const change = (part: Partial<Upstream>) => setUpstream({ ...upstream, ...part });
  const validPort = isPort(port);
  const save = () =>
    apply(async () => {
      await backend.setUpstream(
        {
          ...upstream,
          port: validPort ? Number(port) : 0,
          direct: direct.split(/[\s,]+/).filter(Boolean),
        },
        password,
      );
      setPassword(null);
    });
  return (
    <form
      className="part"
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <h2>Upstream proxy</h2>
      <p className="hint">
        For networks where the internet is reached only through a proxy. PeekWire then sends
        everything through it.
      </p>
      <label className="check">
        <input
          type="checkbox"
          checked={upstream.enabled}
          onChange={(event) => change({ enabled: event.target.checked })}
        />
        Go through another proxy
      </label>
      {upstream.enabled && (
        <>
          <div className="address">
            <select
              aria-label="Kind of proxy"
              value={upstream.kind}
              onChange={(event) => change({ kind: event.target.value as Upstream["kind"] })}
            >
              <option value="http">HTTP</option>
              <option value="socks5">SOCKS5</option>
            </select>
            <input
              className="path"
              aria-label="Host of the proxy"
              placeholder="proxy.example.com"
              spellCheck={false}
              value={upstream.host}
              onChange={(event) => change({ host: event.target.value })}
            />
            <input
              className="port"
              aria-label="Port of the proxy"
              placeholder="8080"
              inputMode="numeric"
              aria-invalid={port !== "" && !validPort}
              value={port}
              onChange={(event) => setPort(event.target.value)}
            />
          </div>
          <div className="address">
            <input
              className="path"
              aria-label="User name"
              placeholder="User name, if it wants one"
              autoComplete="off"
              spellCheck={false}
              value={upstream.user}
              onChange={(event) => change({ user: event.target.value })}
            />
            <input
              className="path"
              type="password"
              aria-label="Password"
              autoComplete="off"
              placeholder={connections.hasPassword ? "Password (saved)" : "Password"}
              value={password ?? ""}
              onChange={(event) => setPassword(event.target.value)}
            />
          </div>
          <label>
            Hosts reached without it
            <textarea
              rows={2}
              spellCheck={false}
              placeholder="*.corp.example.com"
              value={direct}
              onChange={(event) => setDirect(event.target.value)}
            />
          </label>
        </>
      )}
      {(upstream.enabled || saved.enabled) && (
        <button disabled={busy || (upstream.enabled && (!validPort || !upstream.host.trim()))}>
          Save proxy
        </button>
      )}
    </form>
  );
}

function ReversePorts({ backend, busy, connections, apply }: PaneProps) {
  const [port, setPort] = useState("");
  const [target, setTarget] = useState("");
  const { reverse } = connections;
  const list = reverse.map(({ port, target }) => ({ port, target }));
  const add = async () => {
    const added = { port: Number(port), target };
    if (await apply(() => backend.setReverse([...list, added]))) {
      setPort("");
      setTarget("");
    }
  };
  return (
    <form
      className="part"
      onSubmit={(event) => {
        event.preventDefault();
        void add();
      }}
    >
      <h2>Reverse proxy: ports that stand in for a server</h2>
      <p className="hint">
        For an app that cannot use a proxy but lets you change the address of its server. Requests
        to the port on this computer go to the server and appear in the list.
      </p>
      {reverse.length > 0 && (
        <ul className="entries">
          {reverse.map((one) => (
            <li key={one.port}>
              <span>
                <code>http://localhost:{one.port}</code> → <code>{one.target}</code>
                {one.error && <small className="error"> {one.error}</small>}
              </span>
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  void apply(() =>
                    backend.setReverse(list.filter((other) => other.port !== one.port)),
                  )
                }
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="address">
        <input
          className="port"
          aria-label="Port on this computer"
          placeholder="8000"
          inputMode="numeric"
          aria-invalid={port !== "" && !isPort(port)}
          value={port}
          onChange={(event) => setPort(event.target.value)}
        />
        <input
          className="path"
          aria-label="Address of the server"
          placeholder="https://api.example.com"
          spellCheck={false}
          value={target}
          onChange={(event) => setTarget(event.target.value)}
        />
        <button disabled={busy || !isPort(port) || target.trim() === ""}>Add port</button>
      </div>
    </form>
  );
}

function Certificates({ backend, busy, connections, apply }: PaneProps) {
  const [path, setPath] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [hosts, setHosts] = useState("");
  const { certificates } = connections;
  const cancel = () => {
    setPath(null);
    setPassword("");
    setHosts("");
  };
  const add = async () => {
    if (path === null) return;
    if (await apply(() => backend.addClientCertificate(path, password, hosts))) cancel();
  };
  return (
    <form
      className="part"
      onSubmit={(event) => {
        event.preventDefault();
        void add();
      }}
    >
      <h2>Client certificates</h2>
      <p className="hint">
        For servers that ask the app for a certificate (mTLS). The one of the app cannot pass
        through PeekWire, so add it here.
      </p>
      {certificates.length > 0 && (
        <ul className="entries">
          {certificates.map((one) => (
            <li key={one.id}>
              <span>
                <code>{one.hosts}</code> <small>{one.name}</small>
                {one.error && <small className="error"> {one.error}</small>}
              </span>
              <button
                type="button"
                disabled={busy}
                onClick={() => void apply(() => backend.removeClientCertificate(one.id))}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      {path === null ? (
        <button
          type="button"
          disabled={busy}
          onClick={() => void apply(async () => setPath(await backend.choosePath(false)))}
        >
          Add certificate…
        </button>
      ) : (
        <>
          <p>
            <code>{path}</code>
          </p>
          <div className="address">
            <input
              className="path"
              aria-label="Host"
              placeholder="Host, e.g. *.bank.example"
              spellCheck={false}
              autoFocus
              value={hosts}
              onChange={(event) => setHosts(event.target.value)}
            />
            <input
              className="path"
              type="password"
              aria-label="Password of the file"
              placeholder="Password of the file"
              autoComplete="off"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </div>
          <p className="hint">
            A .p12, .pfx or .pem file with the private key. The password is used once and not kept.
          </p>
          <div className="buttons">
            <button className="primary" disabled={busy || hosts.trim() === ""}>
              Add
            </button>
            <button type="button" onClick={cancel}>
              Cancel
            </button>
          </div>
        </>
      )}
    </form>
  );
}

function Schemas({ backend, busy, connections, apply }: PaneProps) {
  const { schemas } = connections;
  return (
    <div className="part">
      <p>
        gRPC and Protobuf send numbers instead of names. With the .proto files of your service,
        PeekWire shows its messages as JSON.
      </p>
      {schemas.length > 0 && (
        <ul className="entries">
          {schemas.map((one) => (
            <li key={one.path}>
              <span>
                <code>{one.path}</code>{" "}
                <small>
                  {one.messages} {one.messages === 1 ? "message" : "messages"}
                </small>
                {one.errors.map((error) => (
                  <small key={error} className="error block">
                    {error}
                  </small>
                ))}
              </span>
              <button
                disabled={busy}
                onClick={() => void apply(() => backend.removeSchema(one.path))}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="buttons">
        <button disabled={busy} onClick={() => void apply(() => backend.addSchemas(true))}>
          Add folder…
        </button>
        <button disabled={busy} onClick={() => void apply(() => backend.addSchemas(false))}>
          Add files…
        </button>
      </div>
      <p className="hint">
        Choose the folder that the import paths in your files begin at. After you change a file, add
        it again.
      </p>
    </div>
  );
}
