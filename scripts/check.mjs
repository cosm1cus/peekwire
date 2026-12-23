// Runs the checks of CI on your own computers, all systems at the same time, and
// reports every failure at once.
//
//   node scripts/check.mjs [windows] [linux] [macos] [--quick]
//
// Without names: this system, Linux in WSL if this is Windows, and the Mac named
// by PEEKWIRE_MAC (as for ssh, such as me@mac.local). --quick leaves out what
// needs a window. Other systems get a copy of the working folder, so nothing has
// to be committed. Settings of the computer, its certificates and its clipboard
// are not touched: tests that need them run only in CI.
import { spawn, spawnSync } from "node:child_process";
import { createWriteStream, existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { availableParallelism, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const here = { win32: "windows", linux: "linux", darwin: "macos" }[process.platform];
const args = process.argv.slice(2);
const quick = args.includes("--quick");
const mac = process.env.PEEKWIRE_MAC;
// Under WSL and ssh this script runs once more, for one system.
const inner = args.includes("--inner");
const logs = join(root, "target", "check");
mkdirSync(logs, { recursive: true });

const named = args.filter((arg) => !arg.startsWith("--"));
const systems = named.length ? named : [here, here === "windows" && "linux", mac && "macos"].filter(Boolean);
const unknown = systems.find((name) => !["windows", "linux", "macos"].includes(name));
if (unknown) throw new Error(`unknown system: ${unknown}`);

const seconds = (since) => `${((Date.now() - since) / 1000).toFixed(0)} s`;

/** Runs a command line and keeps its output in a file. */
function shell(name, command, { env = {}, input } = {}) {
  const log = join(logs, `${name.replace(/\W+/g, "-")}.log`);
  const out = createWriteStream(log);
  return new Promise((done) => {
    const child = spawn(command, {
      cwd: root,
      shell: true,
      env: { ...process.env, ...env },
      stdio: [input ? "pipe" : "ignore", "pipe", "pipe"],
    });
    // The other computer may go away. How the command ends tells about that.
    child.stdin?.on("error", () => {});
    input?.pipe(child.stdin);
    let text = "";
    for (const stream of [child.stdout, child.stderr]) {
      stream.on("data", (data) => {
        out.write(data);
        text += data;
      });
      // What another system reports.
      createInterface({ input: stream }).on("line", (line) => {
        if (!inner && /^(ok  |FAIL|skip) (windows|linux|macos): /.test(line)) console.log(line);
      });
    }
    child.on("close", (code) => {
      out.end();
      done({ ok: code === 0, text, log });
    });
  });
}

const failures = [];

async function step(name, command, options) {
  const start = Date.now();
  const { ok, text, log } = await shell(`${here}: ${name}`, command, options);
  console.log(`${ok ? "ok  " : "FAIL"} ${here}: ${name} (${seconds(start)})`);
  if (!ok) failures.push({ name: `${here}: ${name}`, text, log });
  return ok;
}

/** Everything that this system can check itself. */
async function checkHere() {
  const jobs = process.env.CARGO_BUILD_JOBS ?? String(Math.max(2, availableParallelism() >> 1));
  const env = { CARGO_BUILD_JOBS: jobs, CARGO_TERM_COLOR: "never" };
  const npm = "npm --prefix apps/desktop";
  const wanted = readFileSync(join(root, "apps/desktop/package-lock.json"));
  // What was installed last, by this script.
  const installed = join(root, "apps/desktop/node_modules/.peekwire-lock.json");
  if (!existsSync(installed) || !readFileSync(installed).equals(wanted)) {
    if (!(await step("install", `${npm} ci`))) return;
    writeFileSync(installed, wanted);
  }
  // The app embeds the built window, so without it nothing else makes sense.
  if (!(await step("window", `${npm} run build`))) return;
  const interface_ = step("window tests", `${npm} test`);
  await step("format", "cargo fmt --all --check");
  await step("lint", "cargo clippy --workspace --locked --all-targets -- -D warnings", { env });
  await step("tests", "cargo test --workspace --locked --no-fail-fast", { env });
  await interface_;
  if (quick) return;
  const build = "cargo build --locked -p peekwire-desktop --features tauri/custom-protocol";
  if (await step("app", build, { env })) await checkWindow();
}

async function checkWindow() {
  const app = `target/debug/peekwire${here === "windows" ? ".exe" : ""}`;
  if (here === "windows") {
    // Only one copy can be open, and the open one may be in use.
    const open = spawnSync("tasklist", ["/FI", "IMAGENAME eq peekwire.exe", "/NH"]).stdout.toString();
    if (open.includes("peekwire.exe")) {
      console.log("skip windows: using the window, because PeekWire is open. Close it and try again.");
      return;
    }
    const data = await mkdtemp(join(tmpdir(), "peekwire-check-"));
    await step("using the window", `node .github/window.mjs ${app} "${data}"`);
    // WebView2 lets go of its files a little later. What stays is left to the system.
    await rm(data, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }).catch(() => {});
    return;
  }
  const screen = here === "linux" ? `xvfb-run -a -s "-screen 0 1400x900x24" ` : "";
  await step("using the app", `${screen}bash .github/smoke.sh ${app}`);
}

const LIST = "copied-files.txt";

/**
 * Puts files that arrived in `target/incoming` in their place if they are
 * different. Written anew, they are newer than any build. With the time of the
 * edit, cargo would miss one that was made while an earlier check was running.
 */
function takeCopy(to) {
  for (const file of [LIST, ...readFileSync(join(root, LIST), "utf8").split("\n")].filter(Boolean)) {
    const [content, target] = [readFileSync(join(root, file)), join(to, file)];
    if (existsSync(target) && readFileSync(target).equals(content)) continue;
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, content);
  }
}

/** Deletes files of an earlier copy that are not in this one. */
function dropOldFiles() {
  const read = (name) => (existsSync(join(root, name)) ? readFileSync(join(root, name), "utf8").split("\n") : []);
  const now = new Set(read(LIST));
  for (const file of read(`${LIST}.last`)) {
    if (file && !now.has(file) && existsSync(join(root, file))) unlinkSync(join(root, file));
  }
  writeFileSync(join(root, `${LIST}.last`), [...now].join("\n"));
}

/** Copies the working folder to another computer and runs this script there. */
async function checkThere(name, remote) {
  const start = Date.now();
  // What git knows or would add, so no build results and no secrets.
  const files = spawnSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: root });
  const present = files.stdout.toString().split("\0").filter((file) => file && existsSync(join(root, file)));
  const list = [...new Set(present)].join("\n");
  writeFileSync(join(logs, LIST), list);
  const pack = spawn("tar", ["-cf", "-", "-C", logs, LIST, "-C", root, "-T", "-"], {
    cwd: root,
    stdio: ["pipe", "pipe", "inherit"],
  });
  pack.stdin.end(list);
  const flags = quick ? " --quick" : "";
  const script = [
    `mkdir -p ~/peekwire-check/target/incoming`,
    `cd ~/peekwire-check`,
    `tar -xf - -C target/incoming`,
    `node target/incoming/scripts/check.mjs --take`,
    `node scripts/check.mjs ${name} --inner${flags}`,
  ].join(" && ");
  const { ok, text, log } = await shell(`${name}: all`, remote(script), { input: pack.stdout });
  if (!ok && !/^FAIL /m.test(text)) console.log(`FAIL ${name}: could not run (${seconds(start)})`);
  if (!ok) failures.push({ name, text, log });
}

if (args.includes("--take")) {
  takeCopy(resolve(root, "../.."));
  process.exit();
}
if (inner) dropOldFiles();
const start = Date.now();
await Promise.all(
  systems.map((name) => {
    if (name === here) return checkHere();
    if (name === "linux" && here === "windows") {
      return checkThere(name, (script) => `wsl.exe -- bash -lc "${script}"`);
    }
    if (name === "macos" && mac) return checkThere(name, (script) => `ssh -o BatchMode=yes -o ConnectTimeout=10 ${mac} "zsh -lc '${script}'"`);
    console.log(`skip ${name}: ${name === "macos" ? "set PEEKWIRE_MAC to reach a Mac" : "not possible from here"}`);
  }),
);

for (const { name, text, log } of failures) {
  console.log(`\n===== ${name}${inner ? "" : `, all of it in ${log}`}`);
  console.log(text.trimEnd().split(/\r?\n/).slice(-60).join("\n"));
}
if (!inner) console.log(`\n${failures.length ? "Something failed" : "All good"} after ${seconds(start)}.`);
process.exitCode = failures.length ? 1 : 0;
