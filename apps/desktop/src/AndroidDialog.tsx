import { useCallback, useEffect, useRef, useState } from "react";
import type { Android, AndroidDevice, Backend } from "./api";

interface Props {
  backend: Backend;
  onClose(): void;
}

export function AndroidDialog({ backend, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [android, setAndroid] = useState<Android | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** What happens, or what happened. */
  const [note, setNote] = useState<string | null>(null);

  const read = useCallback(
    () => backend.android().then(setAndroid, (reason) => setError(String(reason))),
    [backend],
  );
  useEffect(() => dialog.current?.showModal(), []);
  useEffect(() => {
    void read();
    // Devices are made and closed in other programs.
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [read]);

  // This may take minutes, and the rest of the window has to work meanwhile.
  const apply = async (what: string, work: () => Promise<string | void>) => {
    setError(null);
    setNote(what);
    setBusy(true);
    const done = await work().catch((reason) => setError(String(reason)));
    await read();
    setNote(done ?? null);
    setBusy(false);
  };

  const connect = ({ name, running }: AndroidDevice) =>
    apply(
      running
        ? `Connecting ${name}.`
        : `Starting ${name}. The first time takes a few minutes.`,
      async () => {
        await backend.openAndroid(name);
        return "Connected. If an app was already open, close and open it again: it keeps its old connections.";
      },
    );
  const install = ({ name }: AndroidDevice) =>
    apply("Installing…", async () =>
      (await backend.installOnAndroid(name)) ? "Installed. Open the app on the device." : undefined,
    );
  const choose = () => apply("Looking…", () => backend.chooseAndroidSdk());

  return (
    <dialog ref={dialog} className="wide" onClose={onClose} aria-label="Android emulator">
      <h1>Android emulator</h1>
      <p>
        See the traffic of Android apps, also of those made by others. On a phone, most apps do not
        accept the certificate of PeekWire. In an emulator they do, and PeekWire sets it up for you.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {android?.sdk === null && (
        <>
          <p>
            This needs the Android SDK with its emulator. The easiest way is to install Android
            Studio. If you have it in another place, choose the folder.
          </p>
          <button disabled={busy} onClick={() => void choose()}>
            Choose the folder of the SDK…
          </button>
        </>
      )}
      {android?.sdk && android.devices.length === 0 && (
        <p>
          There are no devices yet. Make one in Android Studio, under <b>Device Manager</b>. Choose
          an image named <b>Google APIs</b>: those named Google Play keep their certificates to
          themselves.
        </p>
      )}
      {android && android.devices.length > 0 && (
        <ul className="entries">
          {android.devices.map((device) => (
            <li key={device.name}>
              <span>
                {device.name} <small>{stateOf(device)}</small>
              </span>
              {device.connected ? (
                <button disabled={busy} onClick={() => void install(device)}>
                  Install an app…
                </button>
              ) : (
                <button
                  className="primary"
                  disabled={busy}
                  onClick={() => void connect(device)}
                >
                  {device.running ? "Connect" : "Start"}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {note && <p role="status">{note}</p>}
      {android?.sdk && (
        <p className="hint">
          Apps are installed from <code>.apk</code> files, or from an archive of them such as{" "}
          <code>.apks</code>. If an app has several files, choose all of them at once. Some apps do
          not work: those that accept only their own certificate, such as those of many banks, and
          those that open only if Google Play installed them.
        </p>
      )}
      <footer>
        <span className="spacer" />
        <button onClick={onClose}>Close</button>
      </footer>
    </dialog>
  );
}

function stateOf({ running, connected }: AndroidDevice): string {
  if (connected) return "Connected";
  return running ? "Running, not connected" : "Not running";
}
