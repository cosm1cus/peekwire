// Builds the installers and the command line program for all systems on your own computers, at the same time.
//
//   node scripts/installers.mjs [windows] [linux] [macos]
//
// Run it on Windows. Linux is built in Docker and macOS on the Mac named by
// PEEKWIRE_MAC (as for ssh). Everything is built from the last commit, and the
// files end up in target/installers. The Linux packages and the Mac app are also
// opened and used. For public releases use CI: it builds on clean computers.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, createWriteStream, existsSync, mkdirSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const here = { win32: "windows", linux: "linux", darwin: "macos" }[process.platform];
const args = process.argv.slice(2);
const out = join(root, "target", "installers");
const mac = process.env.PEEKWIRE_MAC;

/** Runs a program. Resolves to true if it succeeded. */
function run(command, args, { stdin, log, ...options } = {}) {
  return new Promise((done) => {
    const stdio = [stdin ? "pipe" : "ignore", log ? "pipe" : "inherit", log ? "pipe" : "inherit"];
    const child = spawn(command, args, { cwd: root, stdio, ...options });
    stdin?.pipe(child.stdin);
    child.stdout?.pipe(log, { end: false });
    child.stderr?.pipe(log, { end: false });
    child.on("error", () => done(false));
    child.on("close", (code) => done(code === 0));
  });
}

/** Builds the installers for this system from the sources around this script. */
async function buildHere(log) {
  const options = {
    windows: ["--bundles", "nsis"],
    macos: ["--bundles", "dmg", "--target", "universal-apple-darwin"],
    linux: ["--bundles", "deb,appimage"],
  }[here];
  // Panic messages hold paths of source files. Leave out who built them, and where.
  const cargo = process.env.CARGO_HOME ?? join(homedir(), ".cargo");
  const names = [[homedir(), "home"], [root, "peekwire"], [cargo, "cargo"]];
  const env = {
    ...process.env,
    // Otherwise the Mac app is packed with the help of Finder, which asks for permission on its screen.
    CI: "true",
    CARGO_ENCODED_RUSTFLAGS: names.map(([path, name]) => `--remap-path-prefix=${path}=/${name}`).join("\x1f"),
  };
  // C compilers write paths, too. Microsoft's has no documented option for that.
  if (here !== "windows") env.CFLAGS = names.map(([path, name]) => `-ffile-prefix-map=${path}=/${name}`).join(" ");
  const npm = { cwd: join(root, "apps/desktop"), env, log, shell: here === "windows" };
  if (!(await run("npm", ["ci"], npm))) return false;
  // Installers of earlier versions must not be mixed in.
  const release = join(root, "target", here === "macos" ? "universal-apple-darwin" : "", "release");
  rmSync(join(release, "bundle"), { recursive: true, force: true });
  if (!(await run("npm", ["run", "tauri", "build", "--", "--ci", ...options, "--", "--locked"], npm))) return false;
  mkdirSync(out, { recursive: true });
  for (const file of readdirSync(join(release, "bundle"), { recursive: true })) {
    if (/^PeekWire_.*\.(exe|dmg|deb|AppImage)$/.test(basename(file))) {
      copyFileSync(join(release, "bundle", file), join(out, basename(file)));
    }
  }
  if (!(await run("node", ["scripts/pack-cli.mjs", out], { env, log }))) return false;
  return here === "windows" || (await run("bash", ["scripts/try-installers.sh"], { env, log }));
}

/** Sends the last commit to a place that runs `script`. */
async function buildThere(command, args, log) {
  const pack = spawn("git", ["-c", "core.autocrlf=false", "archive", "HEAD"], { cwd: root });
  return await run(command, args, { stdin: pack.stdout, log });
}

// The sources are replaced, and what was built stays for the next time. With the
// time of the commit (no -m), cargo could take a changed file for built.
const BUILD =
  "find . -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} + && rm -rf target/installers && " +
  "tar -xmf - && node scripts/installers.mjs --inner";

const builders = {
  windows: buildHere,
  async linux(log) {
    const image = ["build", "-q", "-t", "peekwire-installers", "-f", "scripts/installers.Dockerfile", "scripts"];
    if (!(await run("docker", image, { log }))) return false;
    const volumes = ["-v", "peekwire-installers:/work", "-v", `${out}:/out`];
    const script = `${BUILD} && cp target/installers/* /out/`;
    return buildThere("docker", ["run", "--rm", "-i", "-e", "CARGO_BUILD_JOBS", ...volumes, "peekwire-installers", "bash", "-c", script], log);
  },
  async macos(log) {
    const ssh = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"];
    const script = `mkdir -p ~/peekwire-installers && cd ~/peekwire-installers && ${BUILD}`;
    return (
      (await buildThere("ssh", [...ssh, "-o", "ServerAliveInterval=15", mac, `zsh -lc '${script}'`], log)) &&
      run("scp", [...ssh, `${mac}:peekwire-installers/target/installers/*`, "."], { cwd: out, log })
    );
  },
};

if (args.includes("--inner")) {
  process.exit((await buildHere()) ? 0 : 1);
}
if (here !== "windows") throw new Error("run this on Windows");
const changes = spawnSync("git", ["status", "--porcelain"], { cwd: root }).stdout.toString();
if (changes) throw new Error(`commit these changes first:\n${changes}`);
const systems = args.length ? args : ["windows", "linux", "macos"];
const unknown = systems.find((name) => !builders[name]);
if (unknown) throw new Error(`unknown system: ${unknown}`);
if (systems.includes("macos") && !mac) throw new Error("set PEEKWIRE_MAC to reach a Mac");

// Windows and Docker share this computer.
if (systems.includes("windows") && systems.includes("linux")) {
  process.env.CARGO_BUILD_JOBS ??= String(Math.max(2, availableParallelism() >> 1));
}
mkdirSync(out, { recursive: true });
const kinds = { windows: /\.exe$|_windows_/, linux: /\.(deb|AppImage)$|_linux_/, macos: /\.dmg$|_macos_/ };
for (const file of readdirSync(out)) {
  if (systems.some((name) => kinds[name].test(file))) rmSync(join(out, file));
}
mkdirSync(join(root, "target", "check"), { recursive: true });
let failed = false;
await Promise.all(
  systems.map(async (name) => {
    const start = Date.now();
    const file = join(root, "target", "check", `installers-${name}.log`);
    const log = createWriteStream(file);
    const ok = await builders[name](log);
    await new Promise((done) => log.end(done));
    console.log(`${ok ? "ok  " : "FAIL"} ${name} (${((Date.now() - start) / 1000).toFixed(0)} s)`);
    if (ok) return;
    failed = true;
    const text = existsSync(file) ? readFileSync(file, "utf8") : "";
    console.log(`${text.trimEnd().split(/\r?\n/).slice(-40).join("\n")}\n===== all of it in ${file}`);
  }),
);
console.log(readdirSync(out).join("\n"));
process.exitCode = failed ? 1 : 0;
