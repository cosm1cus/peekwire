// Captures a running program with the real window on Windows: chooses curl, turns
// the capture on, looks at the traffic of curl and of another program, changes
// the choice and the port, and lets PeekWire crash.
// node capture.mjs <app> <new folder for its data> [--ci]
// Windows asks for permission, and connections of the computer may be interrupted
// for a moment. In CI nobody is asked, so there it also turns the capture off and
// on again.
import { execFile, spawn } from "node:child_process";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [app, folder, ...flags] = process.argv.slice(2);
const data = resolve(folder);
const [PROXY, OTHER_PORT, DEBUG] = [9290, 9292, 9333];
const CURL = "C:/Windows/System32/curl.exe";
const OTHER = join(data, "other.exe");
const CA = join(data, "ca.pem");
mkdirSync(data, { recursive: true });
copyFileSync(CURL, OTHER);
writeFileSync(join(data, "settings.json"), JSON.stringify({ port: PROXY }));

const report = [];
const say = (line) => {
  console.log(line);
  report.push(line);
};
const check = (name, passed, detail = "") => {
  say(`${passed ? "ok  " : "FAIL"} ${name}${detail ? ` (${detail})` : ""}`);
  if (!passed) process.exitCode = 1;
};
const run = (program, args) =>
  new Promise((done) =>
    execFile(program, args, { timeout: 20_000 }, (error, out, err) =>
      done({ code: error ? (error.code ?? "killed") : 0, out: `${out}`.trim(), err: `${err}`.trim() })));
/** What curl tells: the status, the address it used, and the speed. */
const get = async (program, url) => {
  const { out, err } = await run(program, [
    "-sS", "--noproxy", "*", "-4", "-m", "12", "-o", "NUL", "--ssl-revoke-best-effort",
    ...(program === CURL ? ["--cacert", CA] : []),
    "-w", "%{http_code} %{local_ip} %{speed_download}", url,
  ]);
  const [status, address, speed] = out.split(" ");
  return { ok: status === "200", captured: address === "10.213.77.1", mbits: Math.round((speed * 8) / 1e6), err };
};
const powershell = async (script) => (await run("powershell", ["-NoProfile", "-Command", script])).out;
/** Our adapter and helper, without a trace of which the network is as before. */
const traces = () =>
  powershell(`
    (Get-NetAdapter -IncludeHidden | ? Name -like 'PeekWire*').Name
    (Get-NetRoute | ? DestinationPrefix -in '0.0.0.0/1', '128.0.0.0/1', '::/1', '8000::/1').DestinationPrefix
    (Get-NetTCPConnection -LocalPort ${PROXY}, ${OTHER_PORT} -State Listen -ErrorAction Ignore).LocalPort`);
const until = async (what, attempt, seconds = 20) => {
  const end = Date.now() + seconds * 1000;
  while (Date.now() < end) {
    const value = await Promise.resolve().then(attempt).catch(() => undefined);
    if (value) return value;
    await sleep(250);
  }
  throw new Error(`waited too long for ${what}`);
};

const child = spawn(resolve(app), {
  env: {
    ...process.env,
    PEEKWIRE_DATA_DIR: data,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${DEBUG}`,
  },
  stdio: "inherit",
});
try {
  const page = await until("the window", async () => {
    const list = await (await fetch(`http://127.0.0.1:${DEBUG}/json`)).json();
    return list.find((target) => target.type === "page");
  });
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((open) => (socket.onopen = open));
  const waiting = new Map();
  socket.onmessage = ({ data }) => {
    const { id, result } = JSON.parse(data);
    waiting.get(id)?.(result);
  };
  const call = (method, params) =>
    new Promise((done) => {
      const id = waiting.size + 1;
      waiting.set(id, done);
      socket.send(JSON.stringify({ id, method, params }));
    });
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await call("Runtime.evaluate", {
      expression, awaitPromise: true, returnByValue: true,
    });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  const invoke = (command, args = {}) =>
    evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args)})`);
  const click = (selector, text) =>
    until(`“${text}”`, () => evaluate(`(() => {
      const found = [...document.querySelectorAll(${JSON.stringify(selector)})]
        .find((one) => one.innerText.trim().startsWith(${JSON.stringify(text)}) && !one.disabled
          && !one.querySelector("input:disabled"));
      found?.click();
      return !!found;
    })()`));
  const picture = async (name) => {
    const { data: image } = await call("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(data, `${name}.png`), Buffer.from(image, "base64"));
  };
  /** What PeekWire shows of a program. */
  const requests = async (name) => {
    const { flows } = await invoke("changes", { revision: 0 });
    return flows.filter((flow) => flow.app === name).map((flow) => flow.url);
  };
  const isOn = () => evaluate(`document.querySelector("dialog [role=switch]")?.ariaChecked === "true"`);
  const turnOn = async () => {
    await click("dialog [role=switch]", "Off");
    await until("the capture. Did Windows get your permission?", isOn, 125);
  };

  const add = async () => {
    await evaluate(`(() => {
      const field = document.querySelector("dialog input[type=search]");
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, "curl");
      field.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await click("dialog .find button", "Add curl.exe");
    await until("the choice", async () => (await invoke("capture")).chosen.includes("curl.exe"));
  };

  const before = await get(OTHER, "https://speed.cloudflare.com/__down?bytes=60000000");
  await click("header button", "Start");
  await click("[role=menuitem]", "Running programs");
  await until("the list", () => evaluate(`document.querySelectorAll("dialog li").length > 0`));
  await add();
  console.log("Windows asks for permission now.");
  await turnOn();
  await picture("on");

  const first = await get(CURL, "https://example.com/?first");
  check("the chosen program works", first.ok && first.captured, first.err);
  check("its requests are readable", (await requests("curl")).includes("https://example.com/?first"));
  const other = await get(OTHER, "https://example.com/?other");
  check("another program works", other.ok && other.captured, other.err);
  const during = await get(OTHER, "https://speed.cloudflare.com/__down?bytes=60000000");
  check("and is about as fast", during.ok && (flags.includes("--ci") || during.mbits > before.mbits * 0.5), `${during.mbits} of ${before.mbits} Mbit/s`);
  check("and stays unseen", (await requests("other")).length === 0);
  const name = await run("nslookup", ["example.com", "1.1.1.1"]);
  check("UDP works", /Address[\s\S]*Address/.test(name.out), name.err);

  await invoke("set_port", { port: OTHER_PORT });
  const second = await get(CURL, "https://example.com/?second");
  check("the helper follows the port", second.ok && (await requests("curl")).includes("https://example.com/?second"), second.err);

  await click("dialog li label", "curl.exe");
  await until("the choice", async () => !(await invoke("capture")).chosen.includes("curl.exe"));
  const third = await run(CURL, ["-sS", "--noproxy", "*", "-4", "-m", "12", "-o", "NUL", "-w", "%{http_code}", "https://example.com/?third"]);
  check("a program that is no longer chosen goes past", third.out === "200" && !(await requests("curl")).includes("https://example.com/?third"), third.err);

  if (flags.includes("--ci")) {
    await click("dialog [role=switch]", "On");
    await until("the end", async () => !(await isOn()));
    await until("the usual network", async () => !(await powershell("(Get-NetAdapter -IncludeHidden | ? Name -like 'PeekWire*').Name")));
    check("it can be turned off", (await get(OTHER, "https://example.com/")).ok);
    await add();
    await turnOn();
  }
  check("the capture still works", await invoke("capture").then(({ on, problem }) => on && !problem));
  socket.close();
} catch (error) {
  check("the scenario", false, error.message);
}
// Like a crash.
child.kill();
const left = await until("the usual network", async () => ((await traces()) === "" ? "nothing" : undefined), 30)
  .catch(() => traces());
check("a crash leaves nothing behind", left === "nothing", left);
const last = await get(OTHER, "https://example.com/");
check("the network is as before", last.ok && !last.captured, last.err);
writeFileSync(join(data, "report.txt"), `${report.join("\n")}\nEND\n`);
