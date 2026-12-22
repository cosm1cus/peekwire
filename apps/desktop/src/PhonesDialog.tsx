import { useEffect, useRef, useState } from "react";
import type { Actions } from "./App";
import type { Backend, Device, Phones } from "./api";

interface Props {
  backend: Backend;
  actions: Actions;
  onClose(): void;
}

export function PhonesDialog({ backend, actions, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [phones, setPhones] = useState<Phones | null>(null);
  const [address, setAddress] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    const read = () => void backend.phones().then(setPhones);
    read();
    const timer = setInterval(read, 1000);
    return () => clearInterval(timer);
  }, [backend]);

  // The notice of the window is behind this dialog.
  const apply = (work: () => Promise<void>) =>
    actions.run(async () => {
      setError(null);
      await work().catch((reason) => setError(String(reason)));
      setPhones(await backend.phones());
    });

  const on = phones?.on ?? false;
  const addresses = phones?.addresses ?? [];
  const place = addresses.find((one) => one.address === address) ?? addresses[0];
  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="Phones">
      <div className="title">
        <h1>Phones</h1>
        <button
          className="switch"
          role="switch"
          aria-checked={on}
          disabled={actions.busy || phones === null}
          onClick={() => void apply(() => backend.setNetwork(!on))}
        >
          {on ? "On" : "Off"} <i aria-hidden="true" />
        </button>
      </div>
      <p>
        See the traffic of an iPhone, an Android phone or another computer on your network. Each
        device needs your permission: the code gives it, or you allow it here.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {on && !place && <p className="warning">This computer is not connected to a network.</p>}
      {on && place && (
        <div className="phone">
          {place.qr && (
            <svg
              role="img"
              aria-label="QR code"
              viewBox={`-4 -4 ${place.qr.size + 8} ${place.qr.size + 8}`}
              shapeRendering="crispEdges"
            >
              <path fill="#fff" d={`M-4-4h${place.qr.size + 8}v${place.qr.size + 8}h-${place.qr.size + 8}z`} />
              <path fill="#000" d={place.qr.path} />
            </svg>
          )}
          <ol>
            <li>Connect the phone to the same Wi-Fi as this computer.</li>
            <li>
              Scan the code with its camera, or open this address in its browser:{" "}
              <code>{place.link}</code>
            </li>
            <li>Follow the steps on the page. They set the proxy and install the certificate.</li>
          </ol>
          {addresses.length > 1 && (
            <label>
              Address of this computer
              <select value={place.address} onChange={(event) => setAddress(event.target.value)}>
                {addresses.map((one) => (
                  <option key={one.address} value={one.address}>
                    {one.address} ({one.network})
                  </option>
                ))}
              </select>
            </label>
          )}
          <p className="hint">
            If the page does not open, the firewall of this computer is probably in the way: allow
            PeekWire on private networks. Some guest networks keep devices apart from each other.
          </p>
        </div>
      )}
      {phones && phones.devices.length > 0 && (
        <>
          <h2>Devices</h2>
          <ul className="entries">
            {phones.devices.map((device) => (
              <li key={device.address}>
                <span>
                  {device.name ?? "Unknown device"} <code>{device.address}</code>{" "}
                  <small>{stateOf(device)}</small>
                </span>
                {!device.allowed && (
                  <button
                    className="primary"
                    disabled={actions.busy}
                    onClick={() => void apply(() => backend.allowDevice(device.address))}
                  >
                    Allow
                  </button>
                )}
                <button
                  disabled={actions.busy}
                  title={device.allowed ? "It may no longer use PeekWire" : undefined}
                  onClick={() => void apply(() => backend.forgetDevice(device.address))}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>
          <p className="hint">
            After PeekWire is closed, a phone that still uses it as its proxy has no internet. Turn
            the proxy off in the Wi-Fi settings of the phone. Permissions last until PeekWire is
            closed.
          </p>
        </>
      )}
      <footer>
        <span className="spacer" />
        <button onClick={onClose}>Close</button>
      </footer>
    </dialog>
  );
}

function stateOf(device: Device): string {
  if (!device.allowed) return "Wants to connect";
  if (!device.connected) return "Allowed, but its proxy is not set yet";
  return device.trusts ? "Connected" : "Connected, but the certificate is not installed yet";
}
