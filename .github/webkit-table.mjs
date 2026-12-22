// Fills the list with 100,000 requests inside the app's own window on Linux and
// checks that WebKitGTK stays quick. Needs WebKitWebDriver and `npm run dev`.
import { spawn } from "node:child_process";

const DRIVER = "http://127.0.0.1:4444";
const driver = spawn("WebKitWebDriver", ["--port=4444"], { stdio: "inherit" });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function call(method, path, body) {
  const response = await fetch(DRIVER + path, {
    method,
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(60_000),
  });
  const { value } = await response.json();
  if (!response.ok) throw new Error(`${path}: ${value.error} ${value.message}`);
  return value;
}

const MEASURE = `
  const done = arguments[arguments.length - 1];
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  (async () => {
    const median = (list) => list.sort((a, b) => a - b)[list.length >> 1];
    const scroller = document.querySelector(".scroller");
    const scroll = [];
    for (let i = 0; i < 60; i++) {
      const start = performance.now();
      scroller.scrollTop = (i * 37777) % scroller.scrollHeight;
      scroller.dispatchEvent(new Event("scroll"));
      await wait(0);
      void document.body.offsetHeight;
      scroll.push(performance.now() - start);
    }
    // Typing in the filter, letter by letter.
    const input = document.querySelector(".filter");
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    const type = [];
    for (const text of ["c", "ca", "car", "cart", "cart status:2xx", ""]) {
      const start = performance.now();
      set.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(0);
      void document.body.offsetHeight;
      type.push(performance.now() - start);
      await wait(100);
    }
    // Late timers show how long the window does not react while traffic arrives.
    let latest = 0;
    for (let i = 0; i < 300; i++) {
      const start = performance.now();
      await wait(10);
      latest = Math.max(latest, performance.now() - start - 10);
    }
    // Temporary: which part of a key press is slow, and is it always?
    const nextFrame = () => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
    const steps = async (text, place) => {
      if (place !== undefined) scroller.scrollTop = place * scroller.scrollHeight;
      await wait(200);
      const at = [performance.now()];
      const lap = () => at.push(performance.now());
      const scrollTop = Math.round(scroller.scrollTop);
      set.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      lap();
      void document.body.offsetHeight;
      lap();
      await wait(0);
      lap();
      await nextFrame();
      lap();
      const spent = at.slice(1).map((time, i) => Math.round(time - at[i]));
      return [text, scrollTop, "event/layout/timer/frame", ...spent, document.querySelector(".count").textContent].join(" ");
    };
    const parts = [];
    for (const place of [0, 0.85, 0.85, 1]) {
      parts.push("-- from " + place);
      parts.push(await steps("", place), await steps("c", place), await steps("ca", undefined));
      parts.push(await steps("cart", undefined), await steps("", undefined));
    }
    // The same change of height without React or rows.
    const box = document.createElement("div");
    box.style.cssText = "position:fixed;inset:0;overflow-y:scroll;background:white";
    const tall = box.appendChild(document.createElement("div"));
    document.body.append(box);
    for (const height of [2600000, 2100000, 160000, 2600000]) {
      tall.style.height = height + "px";
      box.scrollTop = height * 0.85;
      await nextFrame();
      const start = performance.now();
      tall.style.height = height * 0.8 + "px";
      void box.offsetHeight;
      const layout = performance.now() - start;
      await nextFrame();
      parts.push("plain box " + height + ": " + Math.round(layout) + " " + Math.round(performance.now() - start));
    }
    box.remove();
    done({
      parts,
      typeEach: type.map(Math.round),
      rows: document.querySelector(".count").textContent,
      scroll: median(scroll),
      typeWorst: Math.max(...type),
      blockedWorst: latest,
    });
  })().catch((error) => done({ error: String(error) }));
`;

try {
  await pause(1000);
  const { sessionId } = await call("POST", "/session", {
    capabilities: {
      alwaysMatch: { "webkitgtk:browserOptions": { binary: `${process.cwd()}/target/debug/peekwire` } },
    },
  });
  const session = `/session/${sessionId}`;
  await call("POST", `${session}/timeouts`, { script: 50_000 });
  await call("POST", `${session}/url`, { url: "http://localhost:1430/?rows=100000&rate=200&demo" });
  await pause(5000);
  const result = await call("POST", `${session}/execute/async`, { script: MEASURE, args: [] });
  console.log(JSON.stringify(result, null, 1));
  await call("DELETE", session);
  if (!(parseInt(result.rows) >= 100_000)) throw new Error("the list is not full");
  if (!(result.scroll < 100 && result.typeWorst < 1000 && result.blockedWorst < 500)) {
    throw new Error("the list is too slow");
  }
} finally {
  driver.kill();
}
