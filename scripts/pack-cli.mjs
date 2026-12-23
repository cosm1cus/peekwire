// Builds the command line program for this system and packs it for download.
//
//   node scripts/pack-cli.mjs <folder>
//
// It has no installer: on a CI computer, one file is easier.
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const out = resolve(process.argv[2] ?? join(root, "target/installers"));
const version = /^version = "(.+)"/m.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))[1];

function run(command, ...args) {
  const { status, error, stdout } = spawnSync(command, args, { cwd: root, stdio: ["ignore", "pipe", "inherit"] });
  if (status !== 0) throw error ?? new Error(`${command} ended with ${status}`);
  return stdout.toString();
}

/** Returns the built file. */
function build(...options) {
  run("cargo", "build", "--release", "--locked", "-p", "peekwire-cli", ...options);
  const folder = options.length ? join("target", options[1]) : "target";
  return join(root, folder, "release", process.platform === "win32" ? "peekwire-cli.exe" : "peekwire-cli");
}

const [system, ending] = { win32: ["windows", "zip"], darwin: ["macos", "tar.gz"], linux: ["linux", "tar.gz"] }[process.platform];
const processor = process.platform === "darwin" ? "universal" : process.arch;
const name = `peekwire-cli_${version}_${system}_${processor}`;
const folder = join(root, "target", "pack", name);
rmSync(folder, { recursive: true, force: true });
mkdirSync(folder, { recursive: true });
mkdirSync(out, { recursive: true });
const program = join(folder, process.platform === "win32" ? "peekwire-cli.exe" : "peekwire-cli");
if (process.platform === "darwin") {
  const both = ["aarch64-apple-darwin", "x86_64-apple-darwin"].map((target) => build("--target", target));
  run("lipo", "-create", ...both, "-output", program);
  run("codesign", "--force", "--sign", "-", program);
} else {
  copyFileSync(build(), program);
}
for (const file of ["LICENSE-MIT", "LICENSE-APACHE"]) copyFileSync(join(root, file), join(folder, file));
// Made by notices.mjs. Only what is published needs it.
const notices = "THIRD-PARTY-NOTICES.html";
if (existsSync(join(root, "target", notices))) copyFileSync(join(root, "target", notices), join(folder, notices));
else if (process.env.CI && process.env.GITHUB_ACTIONS) throw new Error(`${notices} is missing`);
if (!run(program, "--version").includes(version)) throw new Error("the program has another version");

const archive = join(out, `${name}.${ending}`);
rmSync(archive, { force: true });
// The tar of Windows also writes zip files. The one of Git does not.
const tar = process.platform === "win32" ? join(process.env.SystemRoot, "System32/tar.exe") : "tar";
run(tar, ending === "zip" ? "-acf" : "-czf", archive, "-C", dirname(folder), name);
console.log(archive);
