// Makes the pictures of the README again, with invented traffic.
//
//   npm --prefix apps/desktop run dev     # in another terminal
//   node scripts/screenshots.mjs [name of a picture]
//
// Needs Chrome. Set CHROME if it is in an unusual place.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const images = resolve(dirname(fileURLToPath(import.meta.url)), "../docs/images");
const only = process.argv[2];
const chrome = [
  process.env.CHROME,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
].find((path) => path && existsSync(path));
if (!chrome) throw new Error("Chrome was not found. Set CHROME to its path.");

const profile = mkdtempSync(join(tmpdir(), "peekwire-pictures-"));
const browser = spawn(chrome, [
  "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--hide-scrollbars", "about:blank",
]);
try {
  const address = await new Promise((done, failed) => {
    let text = "";
    browser.on("exit", () => failed(new Error(`Chrome ended: ${text}`)));
    browser.stderr.on("data", (data) => {
      const found = /ws:\/\/\S+/.exec((text += data));
      if (found) done(found[0]);
    });
  });
  const [page] = (await (await fetch(`http://${new URL(address).host}/json`)).json()).filter((one) => one.type === "page");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((done) => socket.addEventListener("open", done));
  const waiting = new Map();
  socket.addEventListener("message", ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    if (error) waiting.get(id)?.failed(new Error(error.message));
    else waiting.get(id)?.done(result);
  });
  let last = 0;
  const send = (method, params = {}) => new Promise((done, failed) => {
    waiting.set(++last, { done, failed });
    socket.send(JSON.stringify({ id: last, method, params }));
  });
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  /** Clicks the first visible element with this text, like a mouse. */
  const click = async (selector, text = "") => {
    for (let i = 0; i < 40; i++) {
      const at = await evaluate(`(() => {
        const found = [...document.querySelectorAll(${JSON.stringify(selector)})]
          .find((one) => one.innerText.includes(${JSON.stringify(text)}) && one.getClientRects().length);
        const box = found?.getBoundingClientRect();
        return box && [box.x + Math.min(box.width / 2, 200), box.y + box.height / 2];
      })()`);
      if (at) {
        const mouse = { x: at[0], y: at[1], button: "left", clickCount: 1 };
        await send("Input.dispatchMouseEvent", { ...mouse, type: "mousePressed" });
        await send("Input.dispatchMouseEvent", { ...mouse, type: "mouseReleased" });
        return sleep(400);
      }
      await sleep(100);
    }
    throw new Error(`nothing to click: ${selector} ${text}`);
  };
  /** Opens the window of the demo, does something in it and takes a picture. */
  const picture = async (name, query, prepare, { width = 1360, height = 800, part } = {}) => {
    if (only && only !== name) return;
    await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: false });
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
    await send("Page.navigate", { url: `http://localhost:1430/?rate=0&${query}` });
    await sleep(1500);
    await prepare();
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: height - 2 });
    await sleep(500);
    const clip = part && await evaluate(`(() => {
      const { x, y, width, height } = document.querySelector(${JSON.stringify(part)}).getBoundingClientRect();
      return { x, y, width, height, scale: 1 };
    })()`);
    const { data } = await send("Page.captureScreenshot", { format: "png", ...(clip && { clip }) });
    writeFileSync(join(images, `${name}.png`), Buffer.from(data, "base64"));
    console.log(name);
  };

  await picture("window", "", () => click("[role=row]", "AddToCart"), { width: 1640, height: 940 });
  await picture("rules", "", () => click("header button", "Rules"), { part: "dialog" });
  await picture("ai", "approve", () => {}, { part: "dialog" });
  await picture("programs", "", async () => {
    await click("header button", "Start");
    await click("[role=menuitem]", "Running programs");
    await click("dialog [role=switch]");
    await sleep(1000);
  }, { part: "dialog" });
  await picture("phones", "", async () => {
    await click("header button", "Phones");
    await click("dialog [role=switch]");
  }, { part: "dialog" });
  socket.close();
} finally {
  const ended = new Promise((done) => browser.once("exit", done));
  browser.kill();
  await ended;
  await sleep(500);
  rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
